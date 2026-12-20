//! Seeing the screen: the window in front, with four short ticks drawn around the spot the mouse pointer is on.
//!
//! When no window can be found it is the display under the pointer. The image model gets a small JPEG; agents get a
//! PNG, made only when one asks for it.
//!
//! [`SystemCapturer`] captures through `xcap` and reads the pointer with [`pointer::position`]; [`process`] does the
//! rest on plain pixels so it can be tested without a screen. Capturing blocks: run it on a blocking thread.

pub mod pointer;

use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use fast_image_resize::images::{Image as ResizeImage, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
pub use image;

use self::image::codecs::jpeg::JpegEncoder;
use self::image::{DynamicImage, ExtendedColorType, ImageFormat, Rgba, RgbaImage};

/// Longest edge of the JPEG the image model reads: enough to read interface labels, small enough to upload fast.
pub const LOOK_EDGE: u32 = 1_280;
/// Longest edge of the PNG handed to agents.
pub const SHARE_EDGE: u32 = 2_000;
/// JPEG quality of the image model's copy.
const JPEG_QUALITY: u8 = 80;

/// What the person is told when the OS does not let Noberro see the screen.
pub const PERMISSION_MESSAGE: &str = "I can't see the screen yet. Allow Noberro under System Settings, Privacy \
& Security, Screen & System Audio Recording, then ask again.";

/// The ticks' colour.
const MARK: Rgba<u8> = Rgba([235, 28, 36, 255]);
/// The thin outline around each tick that keeps it visible on red or dark content.
const OUTLINE: Rgba<u8> = Rgba([255, 255, 255, 255]);
/// Marker sizes on an image [`LOOK_EDGE`] pixels long; larger images scale them with their long edge.
const CLEAR_RADIUS: f64 = 26.0;
const TICK_LENGTH: f64 = 14.0;
const TICK_WIDTH: f64 = 2.5;
const OUTLINE_WIDTH: f64 = 1.0;
/// A pixel this dark (or fully transparent) counts as black.
const DARK: u8 = 16;

/// A raw capture before processing.
#[derive(Debug, Clone)]
pub struct Shot {
  /// The pixels.
  pub image: RgbaImage,
  /// The application that owns the window.
  pub app: Option<String>,
  /// The window's title, or the display's name.
  pub title: Option<String>,
  /// Where the pointer is, in `image` pixels, when it is inside the captured area.
  pub pointer: Option<(f64, f64)>,
}

/// A processed capture.
#[derive(Debug)]
pub struct Capture {
  /// The image model's copy: JPEG, long edge at most [`LOOK_EDGE`].
  pub jpeg: Vec<u8>,
  /// Its width.
  pub width: u32,
  /// Its height.
  pub height: u32,
  /// The application that owns the window.
  pub app: Option<String>,
  /// The window's title, or the display's name.
  pub title: Option<String>,
  /// The pointer in the JPEG, when it was inside the captured area.
  pub pointer: Option<(u32, u32)>,
  /// The full capture, for the PNG.
  shot: Shot,
  png: OnceLock<Vec<u8>>,
}

impl Capture {
  /// "Safari, window “Docs”" style words for the capture's source.
  pub fn source(&self) -> String {
    match (&self.app, &self.title) {
      (Some(app), Some(title)) => format!("{app}, window “{title}”"),
      (Some(app), None) => app.clone(),
      (None, Some(title)) => title.clone(),
      (None, None) => "the screen".to_owned(),
    }
  }

  /// Where the pointer is in the PNG for agents, in words, when it was inside the captured area.
  pub fn share_pointer(&self) -> Option<String> {
    let ((width, height), factor) = fit_size(self.shot.image.dimensions(), SHARE_EDGE);
    let (x, y) = self.shot.pointer?;
    Some(pointer_words((to_u32(x * factor), to_u32(y * factor)), (width, height)))
  }

  /// Where the pointer is in the JPEG, in words, when it was inside the captured area.
  pub fn look_pointer(&self) -> Option<String> {
    self.pointer.map(|at| pointer_words(at, (self.width, self.height)))
  }

  /// The PNG for agents (long edge at most [`SHARE_EDGE`], with the marker), made on the first call. Blocking.
  pub fn png(&self) -> Result<&[u8], CaptureError> {
    if let Some(png) = self.png.get() {
      return Ok(png);
    }
    let started = Instant::now();
    let (image, _) = render(&self.shot, SHARE_EDGE)?;
    let mut png = Cursor::new(Vec::new());
    image
      .write_to(&mut png, ImageFormat::Png)
      .map_err(|error| CaptureError::Failed(error.to_string()))?;
    tracing::debug!(
      png_ms = started.elapsed().as_millis(),
      bytes = png.get_ref().len(),
      "capture PNG made"
    );
    Ok(self.png.get_or_init(|| png.into_inner()))
  }
}

/// Capturing failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
  /// The OS does not let this app see the screen; the text tells the person what to do.
  #[error("{0}")]
  Permission(String),
  /// Capturing failed for another reason.
  #[error("could not capture the screen: {0}")]
  Failed(String),
}

/// Takes a capture. Blocking.
pub trait Capturer: Send + Sync {
  /// The window in front, or the display under the pointer.
  fn capture(&self) -> Result<Shot, CaptureError>;
}

/// The real screen.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemCapturer;

impl Capturer for SystemCapturer {
  fn capture(&self) -> Result<Shot, CaptureError> {
    let started = Instant::now();
    check_permission()?;
    let permission = started.elapsed();
    let pointer = pointer::position();
    let failed = |error: xcap::XCapError| CaptureError::Failed(error.to_string());
    let windows = xcap::Window::all().map_err(failed)?;
    // Front to back; the first usable window of the active application is the one in front.
    let front = windows.into_iter().find(|window| {
      window.is_focused().unwrap_or(false)
        && !window.is_minimized().unwrap_or(false)
        && window.width().unwrap_or(0) >= 64
        && window.height().unwrap_or(0) >= 64
    });
    let lookup = started.elapsed();
    if let Some(window) = front {
      let area = area(window.x(), window.y(), window.width(), window.height()).map_err(failed)?;
      let image = window.capture_image().map_err(failed)?;
      tracing::debug!(
        permission_ms = permission.as_millis(),
        lookup_ms = lookup.saturating_sub(permission).as_millis(),
        pixels_ms = started.elapsed().saturating_sub(lookup).as_millis(),
        width = image.width(),
        height = image.height(),
        "window captured"
      );
      let pointer = pointer.and_then(|at| pointer_in(area, at, image.dimensions()));
      return Ok(Shot {
        image,
        app: window.app_name().ok().filter(|name| !name.is_empty()),
        title: window.title().ok().filter(|title| !title.is_empty()),
        pointer,
      });
    }
    let monitor = pointer
      .and_then(|(x, y)| xcap::Monitor::from_point(to_i32(x), to_i32(y)).ok())
      .or_else(|| {
        let monitors = xcap::Monitor::all().ok()?;
        let primary = monitors
          .iter()
          .position(|monitor| monitor.is_primary().unwrap_or(false));
        monitors.into_iter().nth(primary.unwrap_or(0))
      })
      .ok_or_else(|| CaptureError::Failed("no window or display found".to_owned()))?;
    let area = area(monitor.x(), monitor.y(), monitor.width(), monitor.height()).map_err(failed)?;
    let image = monitor.capture_image().map_err(failed)?;
    let pointer = pointer.and_then(|at| pointer_in(area, at, image.dimensions()));
    let name = monitor.friendly_name().or_else(|_| monitor.name()).ok();
    Ok(Shot {
      image,
      app: None,
      title: Some(name.map_or_else(|| "the display".to_owned(), |name| format!("the {name} display"))),
      pointer,
    })
  }
}

/// On macOS, asks for Screen Recording once (the system shows its prompt) and refuses until it is granted.
#[cfg(target_os = "macos")]
fn check_permission() -> Result<(), CaptureError> {
  use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
  if CGPreflightScreenCaptureAccess() {
    return Ok(());
  }
  // Shows the system prompt the first time; afterwards the person changes it in System Settings.
  let _ = CGRequestScreenCaptureAccess();
  Err(CaptureError::Permission(PERMISSION_MESSAGE.to_owned()))
}

#[cfg(not(target_os = "macos"))]
const fn check_permission() -> Result<(), CaptureError> {
  Ok(())
}

type Area = (f64, f64, f64, f64);

fn area(
  x: xcap::XCapResult<i32>,
  y: xcap::XCapResult<i32>,
  width: xcap::XCapResult<u32>,
  height: xcap::XCapResult<u32>,
) -> xcap::XCapResult<Area> {
  Ok((f64::from(x?), f64::from(y?), f64::from(width?), f64::from(height?)))
}

/// `pointer` (in the same desktop coordinates as `area`) as a pixel of an image of `size` showing `area`, or `None`
/// when it is outside.
pub fn pointer_in((x, y, width, height): Area, (px, py): (f64, f64), size: (u32, u32)) -> Option<(f64, f64)> {
  if width <= 0.0 || height <= 0.0 || px < x || py < y || px >= x + width || py >= y + height {
    return None;
  }
  Some((
    (px - x) * f64::from(size.0) / width,
    (py - y) * f64::from(size.1) / height,
  ))
}

/// Downscales to [`LOOK_EDGE`], refuses an all-black capture (macOS without permission), marks the pointer, and encodes
/// the JPEG.
pub fn process(shot: Shot) -> Result<Capture, CaptureError> {
  let (width, height) = shot.image.dimensions();
  if width == 0 || height == 0 {
    return Err(CaptureError::Failed("the capture is empty".to_owned()));
  }
  let started = Instant::now();
  let (image, pointer) = render(&shot, LOOK_EDGE)?;
  let rendered = started.elapsed();
  let (width, height) = image.dimensions();
  let rgb = DynamicImage::ImageRgba8(image).into_rgb8();
  let mut jpeg = Vec::new();
  JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
    .encode(rgb.as_raw(), width, height, ExtendedColorType::Rgb8)
    .map_err(|error| CaptureError::Failed(error.to_string()))?;
  tracing::debug!(
    scale_ring_ms = rendered.as_millis(),
    encode_ms = started.elapsed().saturating_sub(rendered).as_millis(),
    bytes = jpeg.len(),
    "capture processed"
  );
  Ok(Capture {
    jpeg,
    width,
    height,
    app: shot.app.clone(),
    title: shot.title.clone(),
    pointer: pointer.map(|(x, y)| (to_u32(x), to_u32(y))),
    shot,
    png: OnceLock::new(),
  })
}

/// The shot scaled to `edge` with the pointer marked, and the pointer's position. Refuses an all-black capture.
fn render(shot: &Shot, edge: u32) -> Result<(RgbaImage, Option<(f64, f64)>), CaptureError> {
  let (mut image, factor) = fit(&shot.image, edge)?;
  if is_black(&image) {
    return Err(CaptureError::Permission(PERMISSION_MESSAGE.to_owned()));
  }
  let pointer = shot.pointer.map(|(x, y)| (x * factor, y * factor));
  if let Some(center) = pointer {
    let marker = Marker::for_size(image.dimensions());
    draw_marker(&mut image, center, &marker);
  }
  Ok((image, pointer))
}

/// `image` scaled (SIMD bilinear) so its long edge is at most `max`, and the factor applied.
pub fn fit(image: &RgbaImage, max: u32) -> Result<(RgbaImage, f64), CaptureError> {
  let (width, height) = image.dimensions();
  let long = width.max(height);
  if long <= max {
    return Ok((image.clone(), 1.0));
  }
  let failed = |error: &dyn std::fmt::Display| CaptureError::Failed(error.to_string());
  let ((scaled_width, scaled_height), factor) = fit_size((width, height), max);
  let source = ImageRef::new(width, height, image.as_raw(), PixelType::U8x4).map_err(|error| failed(&error))?;
  let mut scaled = ResizeImage::new(scaled_width, scaled_height, PixelType::U8x4);
  let options = ResizeOptions::new()
    .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
    .use_alpha(false);
  Resizer::new()
    .resize(&source, &mut scaled, &options)
    .map_err(|error| failed(&error))?;
  let scaled = RgbaImage::from_raw(scaled_width, scaled_height, scaled.into_vec())
    .ok_or_else(|| CaptureError::Failed("the scaled capture has the wrong size".to_owned()))?;
  Ok((scaled, factor))
}

/// The size of an image of `size` scaled so its long edge is at most `max`, and the factor.
fn fit_size((width, height): (u32, u32), max: u32) -> ((u32, u32), f64) {
  let long = width.max(height);
  if long <= max || long == 0 {
    return ((width, height), 1.0);
  }
  let factor = f64::from(max) / f64::from(long);
  let scaled = |side: u32| to_u32(f64::from(side) * factor).max(1);
  ((scaled(width), scaled(height)), factor)
}

/// Every pixel (or all but 0.1 %) black or transparent: what macOS hands out without Screen Recording permission.
/// Stops at the first content beyond that, so a normal capture costs almost nothing.
pub fn is_black(image: &RgbaImage) -> bool {
  let total = u64::from(image.width()) * u64::from(image.height());
  let allowed = total / 1_000;
  let mut lit = 0_u64;
  for Rgba([r, g, b, a]) in image.pixels() {
    if *a != 0 && (*r).max(*g).max(*b) > DARK {
      lit += 1;
      if lit > allowed {
        return false;
      }
    }
  }
  total > 0
}

/// The pointer marker: four ticks around a clear zone, so nothing is drawn on or next to the pointed spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Marker {
  /// Radius of the clear zone around the pointer; nothing is drawn inside it.
  pub clear: f64,
  /// Length of each tick, outline included.
  pub length: f64,
  /// Width of each tick's red.
  pub width: f64,
  /// Width of the white outline around each tick.
  pub outline: f64,
}

impl Marker {
  /// The marker for an image of `size`: the base sizes up to [`LOOK_EDGE`], scaled with the long edge beyond it.
  pub fn for_size((width, height): (u32, u32)) -> Self {
    let scale = (f64::from(width.max(height)) / f64::from(LOOK_EDGE)).max(1.0);
    Self {
      clear: CLEAR_RADIUS * scale,
      length: TICK_LENGTH * scale,
      width: TICK_WIDTH * scale,
      outline: OUTLINE_WIDTH * scale,
    }
  }
}

/// Draws four ticks pointing in at `center` from outside the marker's clear zone, red with a white outline, clipped to
/// the image. Pixels inside the clear zone are never touched.
pub fn draw_marker(image: &mut RgbaImage, (cx, cy): (f64, f64), marker: &Marker) {
  let (width, height) = image.dimensions();
  if width == 0 || height == 0 {
    return;
  }
  let reach = marker.clear + marker.length;
  let x_range = to_u32((cx - reach).floor())..=to_u32((cx + reach).ceil()).min(width - 1);
  let y_range = to_u32((cy - reach).floor())..=to_u32((cy + reach).ceil()).min(height - 1);
  for y in y_range {
    for x in x_range.clone() {
      let dx = f64::from(x) + 0.5 - cx;
      let dy = f64::from(y) + 0.5 - cy;
      // Each tick lies on one axis: distance along it from the centre, and across it.
      let (along, across) = if dx.abs() >= dy.abs() {
        (dx.abs(), dy.abs())
      } else {
        (dy.abs(), dx.abs())
      };
      if along < marker.clear || along > reach || across > marker.width / 2.0 + marker.outline {
        continue;
      }
      let inner = along >= marker.clear + marker.outline && along <= reach - marker.outline;
      let color = if inner && across <= marker.width / 2.0 {
        MARK
      } else {
        OUTLINE
      };
      image.put_pixel(x, y, color);
    }
  }
}

/// Where `at` is in an image of `size`: "x 640, y 160 in the 1280×320 image (upper center)".
pub fn pointer_words(at: (u32, u32), size: (u32, u32)) -> String {
  format!(
    "x {}, y {} in the {}×{} image ({})",
    at.0,
    at.1,
    size.0,
    size.1,
    region(at, size)
  )
}

/// The ninth of the image `at` is in: "upper left", "center", "lower right", ….
pub fn region((x, y): (u32, u32), (width, height): (u32, u32)) -> &'static str {
  let third = |at: u32, side: u32| (u64::from(at) * 3).checked_div(u64::from(side)).unwrap_or(1).min(2);
  match (third(y, height), third(x, width)) {
    (0, 0) => "upper left",
    (0, 1) => "upper center",
    (0, _) => "upper right",
    (1, 0) => "middle left",
    (1, 1) => "center",
    (1, _) => "middle right",
    (_, 0) => "lower left",
    (_, 1) => "lower center",
    (_, _) => "lower right",
  }
}

/// Writes `png` to `path` atomically, replacing what was there.
pub fn save(png: &[u8], path: &Path) -> std::io::Result<()> {
  let dir = path
    .parent()
    .filter(|dir| !dir.as_os_str().is_empty())
    .unwrap_or_else(|| Path::new("."));
  std::fs::create_dir_all(dir)?;
  let mut file = tempfile::NamedTempFile::new_in(dir)?;
  file.write_all(png)?;
  file.persist(path).map_err(|error| error.error)?;
  Ok(())
}

/// Where the latest capture is kept: `<cache dir>/noberro/screen.png`.
pub fn cache_path() -> Option<PathBuf> {
  dirs::cache_dir().map(|dir| dir.join("noberro").join("screen.png"))
}

/// A float pixel coordinate, rounded and saturated to `u32`.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  reason = "`as` saturates floats (negative to 0), which is wanted for pixel coordinates"
)]
const fn to_u32(value: f64) -> u32 {
  value.round() as u32
}

/// A float desktop coordinate, rounded and saturated to `i32`.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "`as` saturates floats, which is wanted for desktop coordinates"
)]
const fn to_i32(value: f64) -> i32 {
  value.round() as i32
}

#[cfg(test)]
mod tests {
  use super::*;

  const GRAY: Rgba<u8> = Rgba([120, 120, 120, 255]);

  fn gray(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_pixel(width, height, GRAY)
  }

  fn shot(image: RgbaImage, pointer: Option<(f64, f64)>) -> Shot {
    Shot {
      image,
      app: Some("Editor".to_owned()),
      title: Some("main.rs".to_owned()),
      pointer,
    }
  }

  fn reddish(pixel: Rgba<u8>) -> bool {
    let Rgba([r, g, b, _]) = pixel;
    r > 180 && g < 100 && b < 100
  }

  /// Every pixel whose centre lies within `radius` of `center` equals `original`'s.
  fn clear_within(image: &RgbaImage, original: &RgbaImage, (cx, cy): (f64, f64), radius: f64) -> bool {
    image.enumerate_pixels().all(|(x, y, pixel)| {
      let distance = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy);
      distance >= radius || pixel == original.get_pixel(x, y)
    })
  }

  #[test]
  fn the_image_model_gets_a_small_jpeg_and_agents_a_larger_png_made_on_demand() {
    let capture = process(shot(gray(4_000, 1_000), Some((2_000.0, 500.0)))).unwrap();
    assert_eq!((capture.width, capture.height), (1_280, 320));
    assert_eq!(capture.pointer, Some((640, 160)));
    assert_eq!(
      capture.look_pointer().as_deref(),
      Some("x 640, y 160 in the 1280×320 image (center)")
    );
    let jpeg = image::load_from_memory_with_format(&capture.jpeg, ImageFormat::Jpeg)
      .unwrap()
      .to_rgba8();
    assert_eq!(jpeg.dimensions(), (1_280, 320));
    let marker = Marker::for_size((1_280, 320));
    let tick = to_u32(marker.clear + marker.length / 2.0);
    assert!(reddish(*jpeg.get_pixel(640 + tick, 160)), "a tick is in the JPEG");
    assert!(!reddish(*jpeg.get_pixel(640, 160)), "the pointed spot stays clear");
    assert!(capture.png.get().is_none(), "no PNG until an agent needs one");
    let png = image::load_from_memory(capture.png().unwrap()).unwrap().to_rgba8();
    assert_eq!(png.dimensions(), (2_000, 500));
    let marker = Marker::for_size((2_000, 500));
    assert_eq!(
      png.get_pixel(1_000, 250 - to_u32(marker.clear + marker.length / 2.0)),
      &MARK
    );
    assert!(clear_within(&png, &gray(2_000, 500), (1_000.0, 250.0), marker.clear));
    assert_eq!(
      capture.share_pointer().as_deref(),
      Some("x 1000, y 250 in the 2000×500 image (center)")
    );
    assert_eq!(capture.source(), "Editor, window “main.rs”");
  }

  #[test]
  fn a_small_capture_keeps_its_size_and_no_pointer_means_no_marker() {
    let capture = process(shot(gray(300, 200), None)).unwrap();
    assert_eq!((capture.width, capture.height), (300, 200));
    assert_eq!(capture.pointer, None);
    assert_eq!(capture.look_pointer(), None);
    assert_eq!(capture.share_pointer(), None);
    let png = image::load_from_memory(capture.png().unwrap()).unwrap().to_rgba8();
    assert!(png.pixels().all(|pixel| *pixel == GRAY));
  }

  #[test]
  fn the_marker_leaves_the_pointed_spot_untouched_and_ticks_point_in_from_outside() {
    let original = gray(200, 200);
    let mut image = original.clone();
    let marker = Marker::for_size((200, 200));
    assert_eq!(marker.clear, CLEAR_RADIUS);
    draw_marker(&mut image, (100.5, 100.5), &marker);
    assert!(
      clear_within(&image, &original, (100.5, 100.5), marker.clear),
      "clear zone untouched"
    );
    let middle = to_u32(marker.clear + marker.length / 2.0);
    for (x, y) in [
      (100 + middle, 100),
      (100 - middle, 100),
      (100, 100 + middle),
      (100, 100 - middle),
    ] {
      assert_eq!(image.get_pixel(x, y), &MARK, "tick at ({x}, {y})");
    }
    // Thin: the red is 2 to 3 pixels across, with white beside it.
    let across: Vec<_> = (95..=105).map(|x| *image.get_pixel(x, 100 - middle)).collect();
    let red = across.iter().filter(|pixel| **pixel == MARK).count();
    assert!((2..=3).contains(&red), "{red} red pixels across");
    assert!(across.contains(&OUTLINE));
    // Nothing on the diagonals: four ticks, not a ring.
    assert_eq!(image.get_pixel(120, 120), &GRAY);
  }

  #[test]
  fn a_marker_at_the_edge_is_clipped() {
    let original = gray(100, 100);
    let mut corner = original.clone();
    let marker = Marker::for_size((100, 100));
    draw_marker(&mut corner, (0.0, 0.0), &marker);
    let middle = to_u32(marker.clear + marker.length / 2.0);
    assert_eq!(corner.get_pixel(middle, 0), &MARK);
    assert_eq!(corner.get_pixel(0, middle), &MARK);
    assert!(clear_within(&corner, &original, (0.0, 0.0), marker.clear));
    let mut edge = original.clone();
    draw_marker(&mut edge, (99.5, 99.5), &marker);
    assert_eq!(edge.get_pixel(99 - middle, 99), &MARK);
    assert!(clear_within(&edge, &original, (99.5, 99.5), marker.clear));
  }

  #[test]
  fn positions_read_as_regions() {
    assert_eq!(region((10, 10), (1_280, 720)), "upper left");
    assert_eq!(region((640, 360), (1_280, 720)), "center");
    assert_eq!(region((1_270, 700), (1_280, 720)), "lower right");
    assert_eq!(region((640, 10), (1_280, 720)), "upper center");
    assert_eq!(region((10, 360), (1_280, 720)), "middle left");
    assert_eq!(region((0, 0), (0, 0)), "center");
  }

  #[test]
  fn an_all_black_or_transparent_capture_asks_for_permission() {
    let black = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 255]));
    assert_eq!(
      process(shot(black, None)).err(),
      Some(CaptureError::Permission(PERMISSION_MESSAGE.to_owned()))
    );
    assert!(is_black(&RgbaImage::from_pixel(8, 8, Rgba([200, 200, 200, 0]))));
    let mut dark_ui = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 0, 255]));
    dark_ui.put_pixel(3, 3, Rgba([255, 255, 255, 255]));
    assert!(!is_black(&dark_ui), "a dark window with any content is not black");
  }

  #[test]
  fn the_pointer_maps_into_the_image_only_when_inside() {
    let area = (100.0, 50.0, 800.0, 600.0);
    assert_eq!(pointer_in(area, (500.0, 350.0), (1_600, 1_200)), Some((800.0, 600.0)));
    assert_eq!(pointer_in(area, (99.0, 350.0), (1_600, 1_200)), None);
    assert_eq!(pointer_in(area, (900.0, 350.0), (1_600, 1_200)), None);
  }

  #[test]
  fn the_latest_capture_overwrites_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache").join("screen.png");
    save(b"one", &path).unwrap();
    save(b"two", &path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
  }
}
