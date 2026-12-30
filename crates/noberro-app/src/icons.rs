//! Kit icons for windows and hand-drawn template glyphs for the menu bar.

use std::borrow::Cow;

use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::{AssetSource, SharedString};
use noberro_session::Phase;

// Unlike the default component bundle, these SVGs travel with a debug binary too. Include the call
// controls, which are outside Kit's default set, without shipping the entire Lucide catalog.
icon_assets!(
  WindowIcons,
  [
    ArrowDown,
    ArrowUp,
    BookOpen,
    Bot,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    Check,
    CircleCheck,
    CircleUser,
    Close,
    Copy,
    Cpu,
    Ellipsis,
    Eye,
    EyeOff,
    FileText,
    FolderOpen,
    Globe,
    Info,
    KeyRound,
    Loader,
    MessageCircle,
    Mic,
    MicOff,
    Minimize2,
    Minus,
    Network,
    PanelTop,
    Pen,
    PhoneOff,
    Play,
    Plus,
    RefreshCw,
    RotateCcw,
    Search,
    Settings,
    Square,
    SquareTerminal,
  ]
);

/// Bundle artwork, also available when running without a bundle.
pub const APP_ICON: &str = "assets/icon.png";

pub struct AppAssets;

impl AssetSource for AppAssets {
  fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
    if path == APP_ICON {
      return Ok(Some(Cow::Borrowed(include_bytes!("../../../assets/icon.png"))));
    }
    WindowIcons
      .load(path)?
      .map_or_else(|| Assets.load(path), |bytes| Ok(Some(bytes)))
  }

  fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
    let mut paths = Assets.list(path)?;
    paths.extend(WindowIcons.list(path)?);
    if APP_ICON.starts_with(path) {
      paths.push(APP_ICON.into());
    }
    paths.sort_unstable();
    paths.dedup();
    Ok(paths)
  }
}

/// Glyph size in points.
const POINTS: f32 = 18.0;
/// Pixels per point: the images are drawn for Retina and scale down cleanly.
pub const SCALE: f32 = 2.0;
/// Image side in pixels: `POINTS` times `SCALE`.
pub const SIDE: u32 = 36;

/// Which picture the tray shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glyph {
  /// No session: a small, calm waveform.
  Idle,
  /// Watch is on: a short calm waveform beside a solid dot.
  Watching,
  /// Connecting or reconnecting: a row of dots.
  Connecting,
  /// Listening: a tall, even waveform.
  Listening,
  /// Listening with the microphone muted: the waveform faded and struck through.
  Muted,
  /// The model or a tool is working: equal bars.
  Thinking,
  /// The assistant speaks: an uneven waveform.
  Speaking,
  /// The session failed: a short waveform and an exclamation mark.
  Error,
}

impl Glyph {
  /// The glyph for a phase.
  pub const fn for_phase(phase: &Phase, muted: bool) -> Self {
    match phase {
      Phase::Idle => Self::Idle,
      Phase::Watching => Self::Watching,
      Phase::Connecting | Phase::Reconnecting => Self::Connecting,
      Phase::Listening if muted => Self::Muted,
      Phase::Listening => Self::Listening,
      Phase::Thinking => Self::Thinking,
      Phase::Speaking => Self::Speaking,
      Phase::Error(_) => Self::Error,
    }
  }

  /// RGBA pixels, `SIDE` by `SIDE`, black with coverage in alpha. An `update` that waits adds a dot at the bottom
  /// right, except to [`Glyph::Error`], whose own mark is there.
  pub fn rgba(self, update: bool) -> Vec<u8> {
    let mut shapes = self.shapes();
    if update && self != Self::Error {
      let dot = (14.4, 14.4);
      shapes.push(Shape::Erase {
        a: dot,
        b: dot,
        radius: 3.6,
      });
      shapes.push(Shape::Stroke {
        a: dot,
        b: dot,
        radius: 2.5,
        opacity: 1.0,
      });
    }
    render(&shapes)
  }

  fn shapes(self) -> Vec<Shape> {
    match self {
      Self::Idle => bars(&[3.0, 6.0, 9.0, 6.0, 3.0], 1.0),
      Self::Watching => {
        let mut shapes = bars_at(6.0, &[3.0, 6.0, 9.0], 1.0);
        shapes.push(Shape::Stroke {
          a: (14.0, 9.0),
          b: (14.0, 9.0),
          radius: 2.6,
          opacity: 1.0,
        });
        shapes
      }
      Self::Connecting => bars(&[0.0; 5], 1.0),
      Self::Listening => bars(&[4.0, 9.0, 14.0, 9.0, 4.0], 1.0),
      Self::Muted => {
        let mut shapes = bars(&[4.0, 9.0, 14.0, 9.0, 4.0], 0.45);
        let slash = ((2.5, 15.5), (15.5, 2.5));
        shapes.push(Shape::Erase {
          a: slash.0,
          b: slash.1,
          radius: 2.4,
        });
        shapes.push(Shape::Stroke {
          a: slash.0,
          b: slash.1,
          radius: 1.0,
          opacity: 1.0,
        });
        shapes
      }
      Self::Thinking => bars(&[6.0; 5], 1.0),
      Self::Speaking => bars(&[7.0, 14.0, 5.0, 11.0, 7.0], 1.0),
      Self::Error => {
        let mut shapes = bars_at(6.0, &[3.0, 7.0, 11.0], 1.0);
        shapes.push(Shape::Stroke {
          a: (14.5, 3.5),
          b: (14.5, 10.5),
          radius: 1.2,
          opacity: 1.0,
        });
        shapes.push(Shape::Stroke {
          a: (14.5, 14.5),
          b: (14.5, 14.5),
          radius: 1.3,
          opacity: 1.0,
        });
        shapes
      }
    }
  }
}

/// One drawing step, in points.
#[derive(Debug, Clone, Copy)]
enum Shape {
  /// A rounded stroke from `a` to `b` (a dot when they are equal).
  Stroke {
    a: (f32, f32),
    b: (f32, f32),
    radius: f32,
    opacity: f32,
  },
  /// Clears what is under a rounded stroke, leaving a gap around the next one.
  Erase { a: (f32, f32), b: (f32, f32), radius: f32 },
}

/// Vertical bars, 2 pt wide and centered, one per height (in points, between the round caps' centers).
fn bars(heights: &[f32], opacity: f32) -> Vec<Shape> {
  bars_at(POINTS / 2.0, heights, opacity)
}

/// Vertical bars around the column `middle`.
fn bars_at(middle: f32, heights: &[f32], opacity: f32) -> Vec<Shape> {
  let center = POINTS / 2.0;
  let step = 3.5;
  let first = middle - step * (count(heights.len()) - 1.0) / 2.0;
  heights
    .iter()
    .enumerate()
    .map(|(index, height)| {
      let x = step.mul_add(count(index), first);
      Shape::Stroke {
        a: (x, center - height / 2.0),
        b: (x, center + height / 2.0),
        radius: 1.0,
        opacity,
      }
    })
    .collect()
}

/// A small count as `f32` (glyphs have a handful of parts).
fn count(n: usize) -> f32 {
  u16::try_from(n).map_or(f32::MAX, f32::from)
}

/// Distance from `p` to the segment `a`-`b`.
fn segment_distance(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
  let (dx, dy) = (to.0 - from.0, to.1 - from.1);
  let length = dx.mul_add(dx, dy * dy);
  let along = if length > 0.0 {
    ((point.0 - from.0).mul_add(dx, (point.1 - from.1) * dy) / length).clamp(0.0, 1.0)
  } else {
    0.0
  };
  let nearest = (along.mul_add(dx, from.0), along.mul_add(dy, from.1));
  (point.0 - nearest.0).hypot(point.1 - nearest.1)
}

/// Pixel coverage of a shape edge at signed distance `d` (points, negative inside), one pixel of anti-aliasing.
fn coverage(d: f32) -> f32 {
  d.mul_add(-SCALE, 0.5).clamp(0.0, 1.0)
}

fn render(shapes: &[Shape]) -> Vec<u8> {
  let side = usize::try_from(SIDE).unwrap_or(0);
  let pixel = 1.0 / SCALE;
  let mut rgba = vec![0_u8; side * side * 4];
  for (index, chunk) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
    let p = ((count(index % side) + 0.5) * pixel, (count(index / side) + 0.5) * pixel);
    let mut alpha: f32 = 0.0;
    for shape in shapes {
      match *shape {
        Shape::Stroke { a, b, radius, opacity } => {
          alpha = alpha.max(coverage(segment_distance(p, a, b) - radius) * opacity);
        }
        Shape::Erase { a, b, radius } => alpha *= 1.0 - coverage(segment_distance(p, a, b) - radius),
      }
    }
    chunk[3] = byte(alpha);
  }
  rgba
}

/// `alpha` (0..=1) as a byte.
fn byte(alpha: f32) -> u8 {
  let scaled = (alpha.clamp(0.0, 1.0) * 255.0).round();
  (0_u8..=255)
    .find(|value| f32::from(*value) >= scaled)
    .unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
  use std::collections::HashSet;

  use super::*;

  const ALL: [Glyph; 8] = [
    Glyph::Idle,
    Glyph::Watching,
    Glyph::Connecting,
    Glyph::Listening,
    Glyph::Muted,
    Glyph::Thinking,
    Glyph::Speaking,
    Glyph::Error,
  ];

  fn alpha_at(image: &[u8], x: u32, y: u32) -> u8 {
    let index = usize::try_from((y * SIDE + x) * 4 + 3).unwrap();
    image[index]
  }

  #[test]
  fn the_image_side_matches_the_point_size() {
    assert!(POINTS.mul_add(-SCALE, f32::from(u16::try_from(SIDE).unwrap())).abs() < f32::EPSILON);
  }

  #[test]
  fn every_glyph_is_a_distinct_black_template_image() {
    let mut images: Vec<Vec<u8>> = ALL.iter().map(|glyph| glyph.rgba(false)).collect();
    images.extend(
      ALL
        .iter()
        .filter(|glyph| **glyph != Glyph::Error)
        .map(|glyph| glyph.rgba(true)),
    );
    for image in &images {
      assert_eq!(image.len(), usize::try_from(SIDE * SIDE * 4).unwrap());
      assert!(
        image
          .as_chunks::<4>()
          .0
          .iter()
          .all(|px| px[0] == 0 && px[1] == 0 && px[2] == 0)
      );
      assert!(
        image.as_chunks::<4>().0.iter().any(|px| px[3] == 255),
        "something is drawn solid"
      );
    }
    let unique: HashSet<&Vec<u8>> = images.iter().collect();
    assert_eq!(unique.len(), images.len());
  }

  #[test]
  fn glyphs_keep_a_clear_margin_and_are_centered() {
    for (glyph, update) in ALL.into_iter().flat_map(|glyph| [(glyph, false), (glyph, true)]) {
      let image = glyph.rgba(update);
      for i in 0..SIDE {
        for edge in [(i, 0), (0, i), (i, SIDE - 1), (SIDE - 1, i)] {
          assert_eq!(alpha_at(&image, edge.0, edge.1), 0, "{glyph:?} touches the edge");
        }
      }
    }
    let listening = Glyph::Listening.rgba(false);
    assert_eq!(
      alpha_at(&listening, SIDE / 2, 4),
      alpha_at(&listening, SIDE / 2 - 1, SIDE - 5)
    );
  }

  #[test]
  fn the_phase_picks_the_glyph_and_mute_only_marks_listening() {
    assert_eq!(Glyph::for_phase(&Phase::Listening, true), Glyph::Muted);
    assert_eq!(Glyph::for_phase(&Phase::Speaking, true), Glyph::Speaking);
    assert_eq!(Glyph::for_phase(&Phase::Reconnecting, false), Glyph::Connecting);
    assert_eq!(Glyph::for_phase(&Phase::Error("x".to_owned()), false), Glyph::Error);
    assert_eq!(Glyph::for_phase(&Phase::Watching, true), Glyph::Watching);
  }
}
