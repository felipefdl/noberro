//! The floating panel: while a session is open it sits under the menu bar, top center, on a blurred, rounded
//! surface. The voice is the hero: one row of bars that blooms from the middle while the person talks, flows while
//! the assistant speaks, sweeps while it thinks, and breathes while it connects. Beside it, the phase, and under the
//! phase what the conversation has taken: time connected, cost, context. Under the voice, live captions: the
//! person's last line small and dim, the assistant's words as they are heard, the newest ones strongest. It is
//! compact until there is something to read and grows smoothly when there is. While Watch is on and no session
//! is open it shrinks to a small pill. It ignores the mouse, so it never takes focus or blocks what is under it, and
//! it closes shortly after the session ends.

mod wave;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
  App, AppContext as _, Bounds, BoxShadow, Context, Div, Entity, FontFeatures, FontWeight, HighlightStyle, Hsla,
  IntoElement, ParentElement as _, Render, Styled as _, StyledText, Subscription, Task, Window, WindowAppearance,
  WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, hsla, point,
  prelude::FluentBuilder as _, px, rgb, rgba, size,
};
use noberro_session::Phase;

use self::wave::{Eased, Voice};
use crate::platform::{self, Accessibility, PanelShape};
use crate::state::{AppState, Meter, phase_label};

/// The panel's width, and the window's, which never changes.
const WIDTH: f32 = 420.0;
/// The panel's height with nothing to read: the voice row alone.
const COMPACT: f32 = 58.0;
/// The panel's height with only the person's line to read.
const HEARD: f32 = 88.0;
/// The panel's height with captions; the window is this tall and the panel grows inside it.
const EXPANDED: f32 = 140.0;
/// The Watch pill: a dot and "Watching", at one fixed size.
const PILL_WIDTH: f32 = 172.0;
const PILL_HEIGHT: f32 = 34.0;
/// Gap between the menu bar and the panel.
const TOP_GAP: f32 = 10.0;
/// Room around the panel inside its window for the panel's shadow (none above: it hangs from the menu bar).
const SHADOW_ROOM: f32 = 28.0;
/// The voice row: bar width, gap, and the tallest bar.
const BAR_WIDTH: f32 = 3.5;
const BAR_GAP: f32 = 3.5;
const BAR_MIN: f32 = 3.5;
const BAR_MAX: f32 = 30.0;
/// Time constants (seconds) of the easing: levels rise fast and fall slower; the size glides.
const LEVEL_RISE: f32 = 0.045;
const LEVEL_FALL: f32 = 0.18;
const SIZE_EASE: f32 = 0.085;
/// The longest frame step the easing takes, so a stall does not jump.
const MAX_STEP: f32 = 0.05;

/// The right of the voice row: the phase or the tool chip on top, in a slot as tall as the chip, and the meter
/// under it, its line kept whether or not there are numbers, so neither ever moves the other.
const ASIDE_TOP: f32 = 24.0;
const METER_LINE: f32 = 14.0;
const METER_TEXT: f32 = 11.0;
/// Gap between the meter's numbers.
const METER_GAP: f32 = 9.0;
/// The cost's slot, wide enough for `$000.00` in tabular digits; the number sits at its right, so a new digit
/// moves nothing beside it.
const COST_SLOT: f32 = 46.0;
/// The context's slot: `000k/000k` with a known limit, `000k` without.
const CONTEXT_SLOT: f32 = 68.0;
const CONTEXT_SLOT_UNLIMITED: f32 = 36.0;
/// How strong the cost stays while the connection rests and nothing is billed.
const RESTING: f32 = 0.5;

/// Shows and hides the panel window.
pub struct Hud {
  state: Entity<AppState>,
  window: Option<WindowHandle<HudView>>,
  opening: Option<Task<()>>,
  closing: Option<Task<()>>,
  wanted: bool,
}

impl Hud {
  /// A closed panel over `state`.
  pub const fn new(state: Entity<AppState>) -> Self {
    Self {
      state,
      window: None,
      opening: None,
      closing: None,
      wanted: false,
    }
  }

  /// Opens the panel when `visible`; otherwise closes it after `linger`.
  pub fn sync(&mut self, visible: bool, linger: Duration, cx: &mut Context<Self>) {
    self.wanted = visible;
    if visible {
      self.closing = None;
      if self.opening.is_none() && !self.is_open(cx) {
        self.open(cx);
      }
    } else if self.closing.is_none() && (self.window.is_some() || self.opening.is_some()) {
      self.closing = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(linger).await;
        let _ = this.update(cx, |hud, cx| hud.close(cx));
      }));
    }
  }

  fn is_open(&self, cx: &mut App) -> bool {
    self
      .window
      .is_some_and(|window| window.update(cx, |_, _, _| ()).is_ok())
  }

  fn open(&mut self, cx: &mut Context<Self>) {
    let Some(display) = cx.primary_display() else {
      tracing::warn!("no display for the panel");
      return;
    };
    let area = display.visible_bounds();
    let panel = size(px(SHADOW_ROOM.mul_add(2.0, WIDTH)), px(EXPANDED + SHADOW_ROOM));
    let origin = point(area.center().x - panel.width / 2.0, area.origin.y + px(TOP_GAP));
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, panel))),
      display_id: Some(display.id()),
      titlebar: None,
      focus: false,
      show: true,
      kind: WindowKind::PopUp,
      is_movable: false,
      is_resizable: false,
      is_minimizable: false,
      window_background: if platform::accessibility().reduce_transparency {
        WindowBackgroundAppearance::Transparent
      } else {
        WindowBackgroundAppearance::Blurred
      },
      ..WindowOptions::default()
    };
    let state = self.state.clone();
    let opening = cx.open_window(options, move |window, cx| {
      platform::ignore_mouse(window);
      cx.new(|cx| HudView::new(state, cx))
    });
    self.opening = Some(cx.spawn(async move |this, cx| {
      let window = opening.await;
      let _ = this.update(cx, |hud, cx| {
        hud.opening = None;
        match window {
          Ok(window) => {
            hud.window = Some(window);
            if !hud.wanted && hud.closing.is_none() {
              hud.close(cx);
            }
          }
          Err(error) => tracing::warn!(%error, "could not open the panel"),
        }
      });
    }));
  }

  fn close(&mut self, cx: &mut App) {
    self.closing = None;
    if let Some(window) = self.window.take() {
      let _ = window.update(cx, |_, window, _| window.remove_window());
    }
  }
}

/// The panel's content, and the motion it eases between frames.
pub struct HudView {
  state: Entity<AppState>,
  access: Accessibility,
  input: Eased,
  output: Eased,
  width: Eased,
  height: Eased,
  /// When the motion's clock started; it starts over at every rest.
  started: Instant,
  last_frame: Option<Instant>,
  /// The shape last given to the native blur, so it is set only when it changes.
  shaped: Option<PanelShape>,
  _observe: Subscription,
}

impl HudView {
  fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
    let observe = cx.observe(&state, |_, _, cx| cx.notify());
    let (width, height) = target_size(state.read(cx));
    Self {
      state,
      access: platform::accessibility(),
      input: Eased::default(),
      output: Eased::default(),
      width: Eased { value: width },
      height: Eased { value: height },
      started: Instant::now(),
      last_frame: None,
      shaped: None,
      _observe: observe,
    }
  }

  /// Eases the levels and the size toward the state over the time since the last frame; reports whether another
  /// frame is needed to get there.
  fn advance(&mut self, state: &AppState) -> bool {
    let now = Instant::now();
    let dt = self
      .last_frame
      .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(MAX_STEP));
    self.last_frame = Some(now);
    let (input, output) = match state.phase {
      Phase::Listening | Phase::Thinking | Phase::Speaking if state.muted => (0.0, state.output_level),
      Phase::Listening | Phase::Thinking | Phase::Speaking => (state.input_level, state.output_level),
      _ => (0.0, 0.0),
    };
    self.input.step(input, dt, LEVEL_RISE, LEVEL_FALL);
    self.output.step(output, dt, LEVEL_RISE, LEVEL_FALL);
    let (width, height) = target_size(state);
    if self.access.reduce_motion {
      self.width.value = width;
      self.height.value = height;
    } else {
      self.width.step(width, dt, SIZE_EASE, SIZE_EASE);
      self.height.step(height, dt, SIZE_EASE, SIZE_EASE);
    }
    let settled = self.input.settled(input, 0.002)
      && self.output.settled(output, 0.002)
      && self.width.settled(width, 0.25)
      && self.height.settled(height, 0.25);
    if settled {
      self.width.value = width;
      self.height.value = height;
    }
    !settled
  }

  /// The eased level `voice` shows.
  const fn level(&self, voice: Voice) -> f32 {
    match voice {
      Voice::Person => self.input.value,
      Voice::Assistant => self.output.value,
      Voice::Thinking | Voice::Waiting | Voice::Still => 0.0,
    }
  }

  /// Fits the native blur and shadow to the panel as it is drawn this frame.
  fn shape(&mut self, window: &Window) {
    let width = self.width.value.round();
    let height = self.height.value.round();
    let shape = PanelShape {
      x: SHADOW_ROOM + ((WIDTH - width) / 2.0).round(),
      y: 0.0,
      width,
      height,
      radius: radius(height),
    };
    if self.shaped != Some(shape) {
      self.shaped = Some(shape);
      platform::shape_panel(window, shape);
    }
  }
}

/// The panel's width and height for `state`: the pill while only Watch is up, compact with nothing to read, a line
/// taller with only the person's words, and expanded with the assistant's captions or an error.
fn target_size(state: &AppState) -> (f32, f32) {
  if state.phase == Phase::Watching || (!state.phase.is_active() && state.watching()) {
    return (PILL_WIDTH, PILL_HEIGHT);
  }
  let height = if matches!(state.phase, Phase::Error(_)) || !state.assistant_line.is_empty() {
    EXPANDED
  } else if state.user_line.is_empty() {
    COMPACT
  } else {
    HEARD
  };
  (WIDTH, height)
}

/// Corner radius for a panel `height` tall: a capsule when small, a soft card when tall.
fn radius(height: f32) -> f32 {
  (height / 2.0).min(20.0)
}

/// The panel's colors for one appearance.
struct Palette {
  /// The tint over the blur (opaque when transparency is reduced).
  surface: Hsla,
  edge: Hsla,
  text: Hsla,
  dim: Hsla,
  /// The assistant's voice.
  speaking: Hsla,
  thinking: Hsla,
  watching: Hsla,
  error: Hsla,
  /// The shadow's opacity.
  shadow: f32,
}

impl Palette {
  fn new(appearance: WindowAppearance, opaque: bool) -> Self {
    match appearance {
      WindowAppearance::Dark | WindowAppearance::VibrantDark => Self {
        surface: rgba(if opaque { 0x1c1e_22fa } else { 0x1a1c_21a8 }).into(),
        edge: rgba(0xffff_ff1f).into(),
        text: rgb(0x00f2_f3f5).into(),
        dim: rgb(0x0098_9ea8).into(),
        speaking: rgb(0x0086_a2ff).into(),
        thinking: rgb(0x00f0_b45a).into(),
        watching: rgb(0x0045_c4b8).into(),
        error: rgb(0x00ff_6b63).into(),
        shadow: 0.45,
      },
      WindowAppearance::Light | WindowAppearance::VibrantLight => Self {
        surface: rgba(if opaque { 0xfafa_fbfa } else { 0xfcfc_fdb8 }).into(),
        edge: rgba(0x0000_0021).into(),
        text: rgb(0x0016_181d).into(),
        dim: rgb(0x0062_6873).into(),
        speaking: rgb(0x0034_5fe0).into(),
        thinking: rgb(0x00b5_7410).into(),
        watching: rgb(0x0017_8f84).into(),
        error: rgb(0x00d3_3a32).into(),
        shadow: 0.16,
      },
    }
  }
}

impl Render for HudView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let state = self.state.read(cx).clone();
    let easing = self.advance(&state);
    let voice = voice(&state);
    let still = self.access.reduce_motion;
    // Every frame while anything moves: the bars move on their own while there is sound, not only when a level
    // sample arrives, so they never wait on the next event. At rest no frame is asked for, and the next event that
    // changes the state draws again.
    if easing || wave::moving(voice, self.level(voice), still) {
      window.request_animation_frame();
    } else {
      // At rest the motion's clock starts over, so it never grows past what an `f32` keeps exact: a panel up for
      // days while Watch is on would otherwise move in visible steps.
      self.started = Instant::now();
    }
    self.shape(window);
    let palette = Palette::new(window.appearance(), self.access.reduce_transparency);
    let width = self.width.value.round();
    let height = self.height.value.round();
    let panel = div()
      .w(px(width))
      .h(px(height))
      .ml(px(SHADOW_ROOM + ((WIDTH - width) / 2.0).round()))
      .shadow(vec![
        BoxShadow {
          color: hsla(0.0, 0.0, 0.0, palette.shadow),
          offset: point(px(0.0), px(8.0)),
          blur_radius: px(24.0),
          spread_radius: px(-4.0),
          inset: false,
        },
        BoxShadow {
          color: hsla(0.0, 0.0, 0.0, palette.shadow * 0.6),
          offset: point(px(0.0), px(1.0)),
          blur_radius: px(3.0),
          spread_radius: px(0.0),
          inset: false,
        },
      ])
      .rounded(px(radius(height)))
      .border_1()
      .border_color(palette.edge)
      .bg(palette.surface)
      .text_color(palette.text)
      .overflow_hidden();
    let pill = state.phase == Phase::Watching || (!state.phase.is_active() && state.watching());
    let content = if pill {
      watching_pill(&palette)
    } else {
      let t = self.started.elapsed().as_secs_f32();
      let level = self.level(voice);
      div()
        .w_full()
        .flex()
        .flex_col()
        .child(voice_row(&state, voice, level, t, still, &palette))
        .child(captions(&state, &palette))
    };
    div().size_full().child(panel.child(content))
  }
}

/// What the bars show for `state`.
/// The assistant's voice wins while it is heard, whatever the phase says: a turn ends before its audio does.
fn voice(state: &AppState) -> Voice {
  match state.phase {
    Phase::Connecting | Phase::Reconnecting => Voice::Waiting,
    Phase::Idle | Phase::Watching | Phase::Error(_) => Voice::Still,
    _ if state.assistant_heard() => Voice::Assistant,
    Phase::Listening if state.muted => Voice::Still,
    Phase::Listening => Voice::Person,
    Phase::Thinking => Voice::Thinking,
    Phase::Speaking => Voice::Assistant,
  }
}

/// The top row: the bars on the left, and on the right the running tool as a chip, or the phase in a word.
fn voice_row(state: &AppState, voice: Voice, level: f32, t: f32, still: bool, palette: &Palette) -> Div {
  let color = match (&state.phase, voice) {
    (Phase::Error(_), _) => palette.error,
    (_, Voice::Assistant) => palette.speaking,
    (_, Voice::Thinking) => palette.thinking,
    (_, Voice::Person) => palette.text,
    _ => palette.dim,
  };
  let bars = wave::bars(voice, level, t, still);
  let row = div()
    .flex()
    .items_center()
    .gap(px(BAR_GAP))
    .h(px(BAR_MAX))
    .children(bars.iter().map(|bar| {
      div()
        .w(px(BAR_WIDTH))
        .h(px(bar.height.clamp(0.0, 1.0).mul_add(BAR_MAX - BAR_MIN, BAR_MIN)))
        .rounded(px(BAR_WIDTH / 2.0))
        .bg(color.opacity(bar.strength))
    }));
  let top = state
    .tool
    .as_ref()
    .map_or_else(|| phase_aside(state, palette), |tool| tool_chip(tool, palette));
  let aside = div()
    .flex_none()
    .flex()
    .flex_col()
    .items_end()
    .gap(px(2.0))
    .child(div().h(px(ASIDE_TOP)).flex().items_center().child(top))
    .child(meter_line(state.meter(), palette));

  div()
    .h(px(COMPACT - 2.0))
    .flex_none()
    .px(px(18.0))
    .flex()
    .items_center()
    .justify_between()
    .gap(px(12.0))
    .child(row)
    .child(aside)
}

/// The open conversation's numbers, quieter than the phase: the time connected, the cost, and the context, right
/// aligned in tabular digits. The cost and the context keep fixed slots, so a number growing a digit moves nothing
/// but its own left edge; the time comes first, where its growth only meets empty room. While nothing is billed
/// (the connection rests or is not up) a pause mark stands before the time, and the time and the cost fade. An
/// empty line of the same height without a meter.
fn meter_line(meter: Option<Meter>, palette: &Palette) -> Div {
  let line = div()
    .h(px(METER_LINE))
    .flex()
    .items_center()
    .justify_end()
    .gap(px(METER_GAP))
    .text_size(px(METER_TEXT))
    .line_height(px(METER_LINE))
    .text_color(palette.dim)
    .font_features(FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)])))
    .whitespace_nowrap();
  let Some(meter) = meter else {
    return line;
  };
  let paused = palette.dim.opacity(RESTING);
  let slot = |width: f32, text: String| div().flex_none().w(px(width)).text_right().child(text);
  line
    .child(
      div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.0))
        .when(meter.paused, |time| {
          time.text_color(paused).child(pause_mark(palette.dim))
        })
        .child(meter.connected),
    )
    .when_some(meter.cost, |line, cost| {
      line.child(slot(COST_SLOT, cost).when(meter.paused, |cost| cost.text_color(paused)))
    })
    .when_some(meter.context, |line, context| {
      let width = if meter.limited {
        CONTEXT_SLOT
      } else {
        CONTEXT_SLOT_UNLIMITED
      };
      line.child(slot(width, context))
    })
}

/// The running tool, named for people, as a quiet chip.
fn tool_chip(tool: &str, palette: &Palette) -> Div {
  div()
    .flex_none()
    .max_w(px(170.0))
    .h(px(24.0))
    .px(px(10.0))
    .flex()
    .items_center()
    .gap(px(6.0))
    .rounded(px(12.0))
    .bg(palette.text.opacity(0.07))
    .text_size(px(12.0))
    .text_color(palette.text)
    .child(div().flex_none().size(px(6.0)).rounded(px(3.0)).bg(palette.thinking))
    .child(div().truncate().child(tool.to_owned()))
}

/// The phase in a word, with a dot while Watch is on.
fn phase_aside(state: &AppState, palette: &Palette) -> Div {
  let label = if state.phase.is_active() && state.assistant_heard() {
    phase_label(&Phase::Speaking, state.muted)
  } else {
    phase_label(&state.phase, state.muted)
  };
  div()
      .flex_none()
      .flex()
      .items_center()
      .gap(px(6.0))
      .text_size(px(12.0))
      .font_weight(FontWeight::MEDIUM)
      .text_color(if matches!(state.phase, Phase::Error(_)) { palette.error } else { palette.dim })
      // Watch stays visibly on during a session too.
      .when(state.watching(), |aside| {
        aside.child(div().size(px(6.0)).rounded(px(3.0)).bg(palette.watching))
      })
      .child(label)
}

/// The captions under the voice: the person's last line, then the assistant's heard words, the newest strongest.
/// Their boxes have fixed heights, so text arriving never moves anything; the panel's height reveals them.
fn captions(state: &AppState, palette: &Palette) -> Div {
  let body = div().w_full().px(px(18.0)).flex().flex_col().gap(px(4.0));
  if let Phase::Error(message) = &state.phase {
    return body.child(
      div()
        .h(px(60.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .line_clamp(3)
        .text_ellipsis()
        .child(message.clone()),
    );
  }
  let caption = state.caption();
  let faded = caption.faded.min(caption.text.len());
  // Already heard: faded, so the words being spoken now stand out. A highlight color blends over the text color,
  // so fading is what lightens it.
  let assistant = StyledText::new(caption.text).with_highlights([(
    0..faded,
    HighlightStyle {
      fade_out: Some(0.5),
      ..HighlightStyle::default()
    },
  )]);
  body
    .child(
      div()
        .h(px(18.0))
        .text_size(px(12.0))
        .line_height(px(18.0))
        .text_color(palette.dim)
        .truncate()
        .child(state.user_line.clone()),
    )
    .child(
      div()
        .w_full()
        .h(px(44.0))
        .text_size(px(15.0))
        .line_height(px(22.0))
        .font_weight(FontWeight::MEDIUM)
        .line_clamp(2)
        .child(assistant),
    )
}

/// Watch on with no session: a dot and "Watching", nothing else.
fn watching_pill(palette: &Palette) -> Div {
  div()
    .size_full()
    .px(px(14.0))
    .flex()
    .items_center()
    .justify_center()
    .gap(px(8.0))
    .child(div().flex_none().size(px(7.0)).rounded(px(3.5)).bg(palette.watching))
    .child(
      div()
        .min_w_0()
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.text)
        .child(phase_label(&Phase::Watching, false)),
    )
}

/// The pause mark: two small upright bars, drawn so no font has to carry the glyph.
fn pause_mark(color: Hsla) -> Div {
  let bar = || div().w(px(2.0)).h(px(7.0)).rounded(px(1.0)).bg(color);
  div()
    .flex_none()
    .flex()
    .items_center()
    .gap(px(2.0))
    .child(bar())
    .child(bar())
}
