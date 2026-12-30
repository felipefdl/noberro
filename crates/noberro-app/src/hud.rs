//! The floating panel: while a session is open it sits under the menu bar, top center, or where the person last
//! dragged it by its top row, on a blurred, rounded surface. The voice is the hero: one row of bars that blooms from
//! the middle while the person talks, flows while the assistant speaks, sweeps while it thinks, and breathes while it
//! connects. Beside it, the phase, and under the phase what the conversation has taken: time connected, cost,
//! context. Under the voice, live captions: the person's last line small and dim, the assistant's words as they are
//! heard, the newest ones strongest. It is compact until there is something to read and grows smoothly when there is.
//! Chat opens below the same header, replacing the captions. Its lifetime is independent of voice: neither
//! collapsing the panel nor ending voice ends the conversation.

mod orb;
mod profiles;
mod wave;
mod writer;

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::{GlobalState, Root};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Icon, StyledExt as _, box_shadow, h_flex, v_flex};
use gpui_kit::{
  AnyView, App, AppContext as _, Bounds, Context, DisplayId, Div, Entity, FontFeatureTag, FontFeatures, HighlightStyle,
  Hsla, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, ParentElement as _, Pixels, Point, Render,
  Styled as _, StyledText, Subscription, Task, WeakEntity, Window, WindowAppearance, WindowBackgroundAppearance,
  WindowBounds, WindowHandle, WindowKind, WindowOptions, div, hsla, point, prelude::FluentBuilder as _, px, rgb, rgba,
  size, transparent_white,
};
use noberro_session::Phase;

use self::wave::{Eased, Voice};
use crate::app::AppModel;
use crate::chat::{ChatView, Draft, waveform};
use crate::platform::{self, Accessibility, PanelShape};
use crate::state::{AppState, Meter, phase_label};
use crate::window::accent_for_dark;

/// The panel's width, and the window's, which never changes.
const WIDTH: f32 = 512.0;
/// Height of the header controls and diameter of the round buttons.
const BUTTON_SIZE: f32 = 32.0;
/// The panel's height with nothing to read: the voice row alone.
const COMPACT: f32 = 58.0;
/// The panel's height with only the person's line to read.
const HEARD: f32 = 88.0;
/// The panel's height with captions.
const EXPANDED: f32 = 140.0;
/// The transcript and composer extend down from the fixed voice row.
const CHAT_HEIGHT: f32 = 548.0;
/// Gap between the menu bar and the panel.
const TOP_GAP: f32 = 10.0;
/// Room around the panel inside its window for the panel's shadow (none above: it hangs from the menu bar).
const SHADOW_ROOM: f32 = 28.0;
/// Width and height range of each waveform bar.
const BAR_WIDTH: f32 = 3.5;
const BAR_MIN: f32 = 3.5;
const BAR_MAX: f32 = 30.0;
/// Fixed spacing keeps the bars in place as the status and usage change.
const BAR_GAP: f32 = 2.5;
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
const METER_GAP: f32 = 6.0;
/// Room for the pause mark and an hours-long connection.
const TIME_SLOT: f32 = 56.0;
/// The cost's slot, wide enough for `$000.00` in tabular digits; the number sits at its right, so a new digit
/// moves nothing beside it.
const COST_SLOT: f32 = 46.0;
/// The context's slot: `000k/000k` with a known limit, `000k` without.
const CONTEXT_SLOT: f32 = 64.0;
const CONTEXT_SLOT_UNLIMITED: f32 = 36.0;
/// How strong the cost stays while the connection rests and nothing is billed.
const RESTING: f32 = 0.5;
/// Left margin of the top row. The minimize mark sits in it, so showing the mark moves nothing.
const ROW_MARGIN: f32 = 18.0;
/// Hover group of the top row.
const TOP_ROW: &str = "panel-top-row";

/// Where a window was left: its display, and its top left there.
type Place = (DisplayId, Point<Pixels>);

/// Shows and hides the panel window.
pub struct Hud {
  state: Entity<AppState>,
  model: WeakEntity<AppModel>,
  window: Option<WindowHandle<Root>>,
  chat: Option<Entity<Draft>>,
  writer: Option<Entity<writer::Writing>>,
  profile_float: Option<profiles::Flash>,
  minimized: bool,
  /// Chat was open when the panel became the orb.
  orb_from_chat: bool,
  orb_place: Option<Place>,
  /// Set once the panel has been dragged; until then it opens top center.
  panel_place: Option<Place>,
  opening: Option<Task<()>>,
  closing: Option<Task<()>>,
  wanted: bool,
}

impl Hud {
  /// A closed panel over `state`.
  pub const fn new(state: Entity<AppState>, model: WeakEntity<AppModel>) -> Self {
    Self {
      state,
      model,
      chat: None,
      writer: None,
      profile_float: None,
      minimized: false,
      orb_from_chat: false,
      orb_place: None,
      panel_place: None,
      window: None,
      opening: None,
      closing: None,
      wanted: false,
    }
  }

  /// Opens the panel when `visible`; otherwise closes it after `linger`.
  pub fn sync(&mut self, visible: bool, linger: Duration, cx: &mut Context<Self>) {
    self.wanted = visible;
    // A voice action may come from the panel itself. GPUI lends the window to that callback, so
    // probing it with another update here would mistake the open Chat panel for a closed one.
    if self.chat.is_some() || self.writer.is_some() {
      return;
    }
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

  /// Explicit Chat requests work even when automatic voice panels are disabled.
  pub fn set_chat(&mut self, draft: Option<Entity<Draft>>, cx: &mut Context<Self>) {
    self.chat = draft;
    self.closing = None;
    if self.minimized {
      self.restore(cx);
      return;
    }
    if self.chat.is_none() && self.writer.is_none() && !self.wanted {
      self.close(cx);
    } else if self.opening.is_none() && !self.update_chat(cx) {
      self.open(cx);
    }
  }

  /// Replace an open chat's composer without opening a hidden one or expanding the orb.
  pub fn switch_draft(&mut self, draft: Entity<Draft>, cx: &mut Context<Self>) {
    if self.chat.is_some() {
      self.chat = Some(draft);
      if self.chat_visible() {
        self.update_chat(cx);
      }
    }
  }

  pub const fn chat_visible(&self) -> bool {
    self.writer.is_none() && self.chat.is_some() && !self.minimized && self.window.is_some()
  }

  pub const fn is_minimized(&self) -> bool {
    self.minimized
  }

  pub fn minimize(&mut self, draft: Entity<Draft>, cx: &mut Context<Self>) {
    if !self.minimized && self.writer.is_none() {
      self.orb_from_chat = self.chat.is_some();
      self.chat = Some(draft);
      self.set_minimized(true, cx);
    }
  }

  /// Turns the orb back into the panel it came from.
  pub fn unminimize(&mut self, draft: Entity<Draft>, cx: &mut Context<Self>) {
    if self.minimized {
      // Without a voice panel the small panel would close at once, so Chat opens instead.
      let chat = self.orb_from_chat || !self.wanted;
      self.set_chat(chat.then_some(draft), cx);
    }
  }

  fn restore(&mut self, cx: &mut Context<Self>) {
    self.set_minimized(false, cx);
  }

  fn set_minimized(&mut self, minimized: bool, cx: &mut Context<Self>) {
    self.close(cx);
    self.minimized = minimized;
    cx.notify();
    if self.opening.is_none() {
      self.open(cx);
    }
  }

  fn update_chat(&self, cx: &mut App) -> bool {
    self.window.is_some_and(|handle| {
      handle
        .update(cx, |root, window, cx| {
          if let Ok(view) = root.view().clone().downcast::<HudView>() {
            view.update(cx, |view, cx| {
              if let Some(writer) = &self.writer {
                view.set_writer(writer, window, cx);
              } else {
                view.writer = None;
                view.set_chat(self.chat.as_ref(), window, cx);
              }
            });
          }
        })
        .is_ok()
    })
  }

  fn is_open(&self, cx: &mut App) -> bool {
    self
      .window
      .is_some_and(|window| window.update(cx, |_, _, _| ()).is_ok())
  }

  fn open(&mut self, cx: &mut Context<Self>) {
    let minimized = self.minimized;
    let saved = if minimized { self.orb_place } else { self.panel_place };
    let display = saved
      .and_then(|(id, _)| cx.find_display(id))
      .or_else(|| cx.primary_display());
    let Some(display) = display else {
      tracing::warn!("no display for the panel");
      return;
    };
    let area = display.visible_bounds();
    let chat_height = (f32::from(area.size.height) - TOP_GAP - SHADOW_ROOM).clamp(EXPANDED, CHAT_HEIGHT);
    let last = saved.filter(|(id, _)| *id == display.id());
    let origin = last.map(|(_, origin)| origin);
    let bounds = if minimized {
      orb_bounds(area, origin)
    } else {
      panel_bounds(
        area,
        origin,
        if self.chat.is_some() || self.writer.is_some() {
          chat_height
        } else {
          EXPANDED
        },
      )
    };
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(bounds)),
      display_id: Some(display.id()),
      titlebar: None,
      focus: false,
      show: true,
      kind: WindowKind::PopUp,
      // The panel moves itself by its top row. AppKit would otherwise drag it by a hidden title bar, buttons included.
      app_owns_titlebar_drag: !minimized,
      is_resizable: false,
      is_minimizable: false,
      window_background: if minimized || platform::accessibility().reduce_transparency {
        WindowBackgroundAppearance::Transparent
      } else {
        WindowBackgroundAppearance::Blurred
      },
      ..WindowOptions::default()
    };
    let state = self.state.clone();
    let model = self.model.clone();
    let opening = cx.open_window(options, move |window, cx| {
      let view: AnyView = if minimized {
        cx.new(|cx| orb::Orb::new(state, model, window, cx)).into()
      } else {
        cx.new(|cx| HudView::new(state, model, chat_height, last, window, cx))
          .into()
      };
      cx.new(|cx| Root::new(view, window, cx).bg(transparent_white()))
    });
    self.opening = Some(cx.spawn(async move |this, cx| {
      let window = opening.await;
      let _ = this.update(cx, |hud, cx| {
        hud.opening = None;
        match window {
          // The menu or a shortcut can change the requested surface while a window opens.
          Ok(window) if minimized != hud.minimized => {
            let _ = window.update(cx, |_, window, _| window.remove_window());
            hud.open(cx);
          }
          Ok(window) => {
            hud.window = Some(window);
            if !minimized && (hud.chat.is_some() || hud.writer.is_some()) {
              hud.update_chat(cx);
            } else if hud.chat.is_none() && !hud.wanted && hud.closing.is_none() {
              hud.close(cx);
            }
          }
          Err(error) => {
            if minimized {
              hud.minimized = false;
              cx.notify();
              hud.open(cx);
            } else {
              hud.chat = None;
              if let Some(writer) = hud.writer.take() {
                writer.read(cx).close();
              }
            }
            tracing::warn!(%error, "could not open the panel");
          }
        }
      });
    }));
  }

  /// Closes the window and remembers where it was, for the next one of its kind.
  fn close(&mut self, cx: &mut App) {
    self.closing = None;
    let Some(handle) = self.window.take() else { return };
    let place = handle
      .update(cx, |root, window, cx| {
        let place = match root.view().clone().downcast::<HudView>() {
          Ok(panel) => panel.update(cx, |panel, cx| panel.settle(window, cx)),
          Err(_) => place(window, cx),
        };
        window.remove_window();
        place
      })
      .ok()
      .flatten();
    let last = if self.minimized {
      &mut self.orb_place
    } else {
      &mut self.panel_place
    };
    *last = place.or(*last);
  }
}

fn place(window: &Window, cx: &App) -> Option<Place> {
  window.display(cx).map(|display| (display.id(), window.bounds().origin))
}

/// Top center until the panel is dragged, then where it was left, moved only as far as it takes to show all of a
/// panel `height` tall. The top row wins on a display too small for that, since it is what the panel is dragged by.
fn panel_bounds(area: Bounds<Pixels>, last: Option<Point<Pixels>>, height: f32) -> Bounds<Pixels> {
  let panel = window_size(height);
  let origin = last.map_or_else(
    || point(area.center().x - panel.width / 2.0, area.origin.y + px(TOP_GAP)),
    |last| {
      let room = px(SHADOW_ROOM);
      let low = point(area.left() - room, area.top());
      let high = point(area.right() + room - panel.width, area.bottom() - px(height));
      last.min(&high).max(&low)
    },
  );
  Bounds::new(origin, panel)
}

/// Remember a drag for the next minimize, but keep the orb reachable after a display resize.
fn orb_bounds(area: Bounds<Pixels>, last: Option<Point<Pixels>>) -> Bounds<Pixels> {
  let side = px(orb::SIDE);
  let limit = point(area.right() - side, area.bottom() - side);
  let preferred = last.unwrap_or_else(|| point(limit.x - px(18.0), area.center().y - side / 2.0));
  Bounds::new(preferred.clamp(&area.origin, &limit), size(side, side))
}

/// The panel's content, and the motion it eases between frames.
pub struct HudView {
  state: Entity<AppState>,
  model: WeakEntity<AppModel>,
  #[cfg(target_os = "macos")]
  controls: platform::PanelControls,
  chat: Option<Entity<ChatView>>,
  writer: Option<writer::WriterPane>,
  chat_height: f32,
  tall_window: bool,
  /// Where the person dragged the panel. Chat can push the window up from there to fit; closing Chat brings it back.
  place: Option<Place>,
  /// Where the panel was when its top row was pressed, until the drag that may follow is read.
  dragged: Option<Place>,
  access: Accessibility,
  input: Eased,
  output: Eased,
  height: Eased,
  /// When the motion's clock started; it starts over at every rest.
  started: Instant,
  last_frame: Option<Instant>,
  /// `AppKit` measures the blur from the bottom, so resizing the window changes its origin too.
  shaped: Option<(PanelShape, Pixels)>,
  _observe: Subscription,
}

impl HudView {
  fn new(
    state: Entity<AppState>,
    model: WeakEntity<AppModel>,
    chat_height: f32,
    place: Option<Place>,
    window: &Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let observe = cx.observe(&state, |_, _, cx| cx.notify());
    if let Some(model) = model.upgrade() {
      cx.observe(&model, |_, _, cx| cx.notify()).detach();
    }
    let height = target_height(state.read(cx));
    Self {
      state,
      model,
      #[cfg(target_os = "macos")]
      controls: platform::PanelControls::new(window),
      chat: None,
      writer: None,
      chat_height,
      tall_window: window.viewport_size().height > px(EXPANDED + SHADOW_ROOM),
      place,
      dragged: None,
      access: platform::accessibility(),
      input: Eased::default(),
      output: Eased::default(),
      height: Eased { value: height },
      started: Instant::now(),
      last_frame: None,
      shaped: None,
      _observe: observe,
    }
  }

  fn activate(&mut self, window: &mut Window, cx: &Context<Self>) {
    if !self.tall_window {
      self.tall_window = true;
      window.resize(window_size(self.chat_height));
      self.fit(window, cx);
    }
    window.activate_window();
  }

  fn set_chat(&mut self, draft: Option<&Entity<Draft>>, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(draft) = draft {
      let Some(model) = self.model.upgrade() else { return };
      self.activate(window, cx);
      if let Some(chat) = &self.chat
        && &chat.read(cx).draft == draft
      {
        chat.update(cx, |view, cx| view.focus(window, cx));
      } else {
        self.chat = Some(cx.new(|cx| ChatView::new(model, draft.clone(), window, cx)));
      }
    } else {
      self.chat = None;
      window.blur(cx);
    }
    cx.notify();
  }

  /// Where the person left the panel, read from the window after a drag. A press that moved nothing is not a drag.
  fn settle(&mut self, window: &Window, cx: &App) -> Option<Place> {
    if let Some(start) = self.dragged.take() {
      self.place = place(window, cx).filter(|end| *end != start).or(self.place);
    }
    self.place
  }

  /// Moves a dragged panel so all of it shows at the window's current height, as near as possible to its place.
  fn fit(&mut self, window: &Window, cx: &App) {
    let height = if self.tall_window { self.chat_height } else { EXPANDED };
    if let Some((id, origin)) = self.settle(window, cx)
      && let Some(display) = window.display(cx)
      && display.id() == id
    {
      let fitted = panel_bounds(display.visible_bounds(), Some(origin), height).origin;
      platform::move_panel(window, fitted - window.bounds().origin, cx);
    }
  }

  /// Makes `row` move the window. A press on one of its buttons stays a click.
  fn draggable(row: Div, cx: &Context<Self>) -> Div {
    row
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(|panel, _, window, cx| {
          GlobalState::suppress_text_selection(cx);
          if !window.default_prevented() {
            panel.settle(window, cx);
            panel.dragged = place(window, cx);
            window.start_window_move();
          }
        }),
      )
      .on_mouse_move(cx.listener(|panel, event: &MouseMoveEvent, window, cx| {
        // The native move loop may consume the release, so the next free move is what ends a drag.
        if event.pressed_button.is_none() && panel.dragged.is_some() {
          panel.fit(window, cx);
        }
      }))
  }

  /// Eases the levels and the size toward the state over the time since the last frame; reports whether another
  /// frame is needed to get there.
  fn advance(&mut self, state: &AppState) -> bool {
    let now = Instant::now();
    let dt = self
      .last_frame
      .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(MAX_STEP));
    self.last_frame = Some(now);
    let (input, output) = self.writer.as_ref().map_or(
      match state.phase {
        Phase::Listening | Phase::Thinking | Phase::Speaking if state.muted => (0.0, state.output_level),
        Phase::Listening | Phase::Thinking | Phase::Speaking => (state.input_level, state.output_level),
        _ => (0.0, 0.0),
      },
      |writer| (writer.levels.input, writer.levels.output),
    );
    self.input.step(input, dt, LEVEL_RISE, LEVEL_FALL);
    self.output.step(output, dt, LEVEL_RISE, LEVEL_FALL);
    let height = if self.writer.is_some() || self.chat.is_some() {
      self.chat_height
    } else {
      target_height(state)
    };
    if self.access.reduce_motion {
      self.height.value = height;
    } else {
      self.height.step(height, dt, SIZE_EASE, SIZE_EASE);
    }
    let settled =
      self.input.settled(input, 0.002) && self.output.settled(output, 0.002) && self.height.settled(height, 0.25);
    if settled {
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

  /// The same geometry drives the panel, its native blur and the clipping of the button hit area.
  const fn shape(&self) -> PanelShape {
    let height = self.height.value.round();
    PanelShape {
      x: SHADOW_ROOM,
      y: 0.0,
      width: WIDTH,
      height,
      radius: 20.0,
    }
  }

  fn profile_label<'a>(&self, cx: &'a App) -> Option<&'a str> {
    crate::app::profile_label(self.model.upgrade()?.read(cx).config())
  }

  fn buttons(&self, state: &AppState, palette: &Palette, cx: &App) -> Div {
    let expanded = self.chat.is_some();
    let active = state.phase.is_active();
    let buttons = h_flex().flex_none().gap(px(8.0));
    let buttons = if active {
      self.voice_buttons(buttons, state.muted, palette, cx)
    } else if expanded {
      buttons.child(
        panel_button("panel-talk", palette.speaking.opacity(0.12), palette.speaking, cx)
          .px(px(14.0))
          .child(waveform(18.0, palette.speaking))
          .child(div().font_semibold().child("Talk"))
          .accessibility_label("Talk")
          .tooltip("Start voice")
          .on_click(panel_action(self.model.clone(), |model, _| model.start_voice())),
      )
    } else {
      buttons
    };

    let (icon, label) = match (expanded, active) {
      (false, _) => (IconName::MessageCircle, "Open chat"),
      (true, true) => (IconName::ChevronUp, "Collapse chat"),
      (true, false) => (IconName::Close, "Close chat"),
    };
    buttons.child(
      Button::new("panel-chat")
        .icon(icon)
        .ghost()
        .size(px(BUTTON_SIZE))
        .rounded(px(BUTTON_SIZE / 2.0))
        .text_color(palette.text)
        .accessibility_label(label)
        .tooltip(label)
        .on_click(panel_action(self.model.clone(), move |model, cx| {
          if expanded {
            model.collapse_chat(cx);
          } else {
            model.show_chat(cx);
          }
        })),
    )
  }

  /// A small mark at the left edge of the top row, there only while the pointer is on the row. The keyboard skips
  /// it, since focus would land on something unseen: Chat's menu and the Toggle orb shortcut do the same.
  fn minimize_button(&self, palette: &Palette) -> Div {
    h_flex()
      .absolute()
      .left_0()
      .top_0()
      .h_full()
      .opacity(0.0)
      .group_hover(TOP_ROW, |mark| mark.opacity(1.0))
      .child(
        Button::new("panel-minimize")
          .text()
          .child(Icon::new(IconName::Minimize2).size(px(10.0)))
          .w(px(ROW_MARGIN))
          .h(px(BUTTON_SIZE))
          .text_color(palette.dim)
          .tab_stop(false)
          .accessibility_label("Minimize to orb")
          .tooltip("Minimize to orb")
          .on_click(panel_action(self.model.clone(), |model, cx| model.minimize_chat(cx))),
      )
  }

  fn voice_buttons(&self, buttons: Div, muted: bool, palette: &Palette, cx: &App) -> Div {
    let (mic, fill, glyph) = if muted {
      (IconName::MicOff, palette.text, palette.surface.alpha(1.0))
    } else {
      (IconName::Mic, palette.text.opacity(0.1), palette.text)
    };
    buttons
      .child(
        panel_button("panel-mute", fill, glyph, cx)
          .icon(mic)
          .w(px(BUTTON_SIZE))
          .accessibility_label(if muted { "Unmute microphone" } else { "Mute microphone" })
          .toggled(muted)
          .on_click(panel_action(self.model.clone(), |model, cx| {
            if model.state().read(cx).phase.is_active() {
              model.toggle_mute(cx);
            }
          })),
      )
      .child(
        panel_button("panel-end", rgb(0x00dc_3438).into(), rgb(0x00ff_ffff).into(), cx)
          .icon(IconName::PhoneOff)
          .w(px(BUTTON_SIZE))
          .accessibility_label("End voice")
          .on_click(panel_action(self.model.clone(), |model, cx| model.end_voice(cx))),
      )
  }
}

/// Talk and the call controls share space. A double-click must not also press the replacement button.
fn panel_action(
  model: WeakEntity<AppModel>,
  action: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) {
  move |event, _, cx| {
    if event.click_count() == 1 {
      let _ = model.update(cx, &action);
    }
  }
}

fn panel_button(id: &'static str, fill: Hsla, glyph: Hsla, cx: &App) -> Button {
  let style = ButtonCustomVariant::new(cx)
    .foreground(glyph)
    .hover(fill.blend(glyph.opacity(0.1)))
    .active(fill.blend(glyph.opacity(0.2)));
  Button::new(id)
    .custom(style)
    .bg(fill)
    .h(px(BUTTON_SIZE))
    .rounded(px(BUTTON_SIZE / 2.0))
}

/// Compact with nothing to read, a line taller with only the person's words, and expanded with captions or an error.
const fn target_height(state: &AppState) -> f32 {
  if matches!(state.phase, Phase::Error(_)) || !state.assistant_line.is_empty() {
    EXPANDED
  } else if state.user_line.is_empty() {
    COMPACT
  } else {
    HEARD
  }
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
        speaking: accent_for_dark(true),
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
        speaking: accent_for_dark(false),
        thinking: rgb(0x00b5_7410).into(),
        watching: rgb(0x0017_8f84).into(),
        error: rgb(0x00d3_3a32).into(),
        shadow: 0.16,
      },
    }
  }
}

fn window_size(height: f32) -> gpui_kit::Size<gpui_kit::Pixels> {
  size(px(SHADOW_ROOM.mul_add(2.0, WIDTH)), px(height + SHADOW_ROOM))
}

fn surface(shape: PanelShape, palette: &Palette) -> Div {
  div()
    .w(px(shape.width))
    .h(px(shape.height))
    .ml(px(shape.x))
    .shadow(vec![
      box_shadow(
        px(0.0),
        px(8.0),
        px(24.0),
        px(-4.0),
        hsla(0.0, 0.0, 0.0, palette.shadow),
      ),
      box_shadow(
        px(0.0),
        px(1.0),
        px(3.0),
        px(0.0),
        hsla(0.0, 0.0, 0.0, palette.shadow * 0.6),
      ),
    ])
    .rounded(px(shape.radius))
    .border_1()
    .border_color(palette.edge)
    .bg(palette.surface)
    .text_color(palette.text)
    .overflow_hidden()
}

impl Render for HudView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let state = self.state.read(cx);
    let easing = self.advance(state);
    let voice = self
      .writer
      .as_ref()
      .map_or_else(|| voice(state), writer::WriterPane::voice);
    let still = self.access.reduce_motion;
    // Every frame while anything moves: the bars move on their own while there is sound, not only when a level
    // sample arrives, so they never wait on the next event. At rest no frame is asked for, and the next event that
    // changes the state draws again.
    if easing || wave::moving(voice, self.level(voice), still) {
      window.request_animation_frame();
    } else {
      // Reset the clock while still so a panel left open for days never loses animation precision.
      self.started = Instant::now();
    }
    let shape = self.shape();
    let expanded = self.chat.is_some() || self.writer.is_some();
    if self.tall_window && !expanded && shape.height <= EXPANDED {
      self.tall_window = false;
      window.resize(window_size(EXPANDED));
      self.fit(window, cx);
    }
    let geometry = (shape, window.viewport_size().height);
    if self.shaped != Some(geometry) {
      self.shaped = Some(geometry);
      platform::shape_panel(window, shape);
    }
    let palette = Palette::new(window.appearance(), self.access.reduce_transparency);
    // Without Chat only the top row takes the mouse: clicks on the captions reach the app underneath.
    #[cfg(target_os = "macos")]
    self.controls.set_bounds(Bounds::new(
      point(px(shape.x), px(shape.y)),
      size(
        px(shape.width),
        px(if expanded {
          shape.height
        } else {
          shape.height.min(COMPACT)
        }),
      ),
    ));
    let panel = surface(shape, &palette);
    let content = if let Some(writer) = &self.writer {
      self.writer_content(writer, &palette, cx)
    } else {
      let t = self.started.elapsed().as_secs_f32();
      let level = self.level(voice);
      let buttons = self.buttons(state, &palette, cx);
      let profile = self.profile_label(cx);
      let header = Self::draggable(h_flex(), cx)
        .relative()
        .group(TOP_ROW)
        .h(px(COMPACT - 2.0))
        .flex_none()
        .pl(px(ROW_MARGIN))
        .pr(px(12.0))
        .gap(px(16.0))
        .child(if expanded && !state.phase.is_active() {
          profile.map_or_else(
            || h_flex().flex_1().child(Label::new("Noberro").font_semibold()),
            |name| {
              h_flex()
                .flex_1()
                .min_w_0()
                .child(div().w(px(160.0)).truncate().font_semibold().child(name.to_owned()))
            },
          )
        } else {
          let wave = wave_row(voice, level, t, still, voice_color(state, voice, &palette), profile);
          voice_row(state, wave, &palette)
        })
        .child(buttons)
        .child(self.minimize_button(&palette));
      let body = v_flex().w_full().child(header);
      if let Some(chat) = &self.chat {
        body.child(
          div()
            .flex_none()
            .h(px(self.chat_height - COMPACT))
            .border_t_1()
            .border_color(palette.edge)
            .child(chat.clone()),
        )
      } else {
        body.child(captions(state, &palette))
      }
    };
    let model = self.model.clone();
    let writing = self.writer.as_ref().map(|writer| writer.writing.clone());
    div().size_full().child(panel.child(content)).when(expanded, |panel| {
      panel.capture_key_down(move |event, _, cx| {
        if let Some(writing) = &writing {
          writer::key(writing, event, cx);
          return;
        }
        let key = &event.keystroke;
        if key.key == "escape" || (key.key == "w" && key.modifiers.platform) {
          cx.stop_propagation();
          let _ = model.update(cx, |model, cx| model.collapse_chat(cx));
        }
      })
    })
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

/// The color of the bars, in the panel and in the orb.
const fn voice_color(state: &AppState, voice: Voice, palette: &Palette) -> Hsla {
  match (&state.phase, voice) {
    (Phase::Error(_), _) => palette.error,
    (_, Voice::Assistant) => palette.speaking,
    (_, Voice::Thinking) => palette.thinking,
    (_, Voice::Person) => palette.text,
    _ => palette.dim,
  }
}

fn wave_row(voice: Voice, level: f32, t: f32, still: bool, color: Hsla, profile: Option<&str>) -> Div {
  let bars = wave::bars(voice, level, t, still);
  let height = if profile.is_some() { 18.0 } else { BAR_MAX };
  let wave = h_flex()
    .flex_none()
    .gap(px(BAR_GAP))
    .h(px(height))
    .children(bars.iter().map(|bar| {
      div()
        .w(px(BAR_WIDTH))
        .h(px(bar.height.clamp(0.0, 1.0).mul_add(height - BAR_MIN, BAR_MIN)))
        .rounded(px(BAR_WIDTH / 2.0))
        .bg(color.opacity(bar.strength))
    }));
  if let Some(name) = profile {
    v_flex()
      .flex_none()
      .w(px(160.0))
      .gap_1()
      .child(
        div()
          .w_full()
          .text_xs()
          .font_semibold()
          .truncate()
          .child(name.to_owned()),
      )
      .child(wave)
  } else {
    wave
  }
}

/// The top row: the bars on the left, and on the right the running tool as a chip, or the phase in a word.
fn voice_row(state: &AppState, row: Div, palette: &Palette) -> Div {
  let top = h_flex().h(px(ASIDE_TOP));
  let top = if let Some(tool) = &state.tool {
    top.child(tool_chip(tool, palette))
  } else {
    top.child(phase_aside(state, palette))
  };
  let aside = v_flex()
    .flex_1()
    .items_start()
    .gap(px(2.0))
    .child(top)
    .child(meter_line(state.meter(), palette));

  h_flex()
    .flex_1()
    .min_w_0()
    .overflow_hidden()
    .gap(px(14.0))
    .child(row)
    .child(aside)
}

/// Align the timer with the phase above it. The other readings stay in fixed slots as digits
/// change, with room for a pause mark when the connection isn't being billed.
fn meter_line(meter: Option<Meter>, palette: &Palette) -> Div {
  const TABULAR_NUMBERS: FontFeatureTag = FontFeatureTag::expect_valid(*b"tnum");
  static TABULAR: LazyLock<FontFeatures> = LazyLock::new(|| FontFeatures::new([(TABULAR_NUMBERS, 1)]));
  let line = h_flex()
    .h(px(METER_LINE))
    .w_full()
    .justify_between()
    .gap(px(METER_GAP))
    .text_size(px(METER_TEXT))
    .line_height(px(METER_LINE))
    .text_color(palette.dim)
    .font_features(TABULAR.clone())
    .whitespace_nowrap();
  let Some(meter) = meter else {
    return line;
  };
  let paused = palette.dim.opacity(RESTING);
  let slot = |width: f32, text: String| div().flex_none().w(px(width)).text_right().child(text);
  line
    .child(
      h_flex()
        .flex_none()
        .w(px(TIME_SLOT))
        .gap(px(5.0))
        .child(meter.connected)
        .when(meter.paused, |time| {
          time.text_color(paused).child(pause_mark(7.0, palette.dim))
        }),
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
fn tool_chip(tool: &str, palette: &Palette) -> Tag {
  Tag::custom(palette.text.opacity(0.07), palette.text, transparent_white())
    .flex_none()
    .max_w(px(170.0))
    .h(px(ASIDE_TOP))
    .gap(px(6.0))
    .rounded_full()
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
  h_flex()
    .flex_none()
    .gap(px(6.0))
    .child(
      Label::new(label)
        .text_xs()
        .font_medium()
        .text_color(if matches!(state.phase, Phase::Error(_)) {
          palette.error
        } else {
          palette.dim
        }),
    )
    // Watch stays visibly on during a session too.
    .when(state.watching(), |aside| {
      aside.child(div().size(px(6.0)).rounded(px(3.0)).bg(palette.watching))
    })
}

fn error_caption(message: &str) -> Div {
  div()
    .h(px(60.0))
    .text_size(px(14.0))
    .line_height(px(20.0))
    .line_clamp(3)
    .text_ellipsis()
    .child(message.to_owned())
}

/// The captions under the voice: the person's last line, then the assistant's heard words, the newest strongest.
/// Their boxes have fixed heights, so text arriving never moves anything; the panel's height reveals them.
fn captions(state: &AppState, palette: &Palette) -> Div {
  let body = v_flex().w_full().px(px(18.0)).gap(px(4.0));
  if let Phase::Error(message) = &state.phase {
    return body.child(error_caption(message));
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
        .font_medium()
        .line_clamp(2)
        .child(assistant),
    )
}

/// The pause mark, `height` tall: two upright bars, drawn so no font has to carry the glyph.
fn pause_mark(height: f32, color: Hsla) -> Div {
  let width = height * 2.0 / 7.0;
  let bar = || div().w(px(width)).h(px(height)).rounded(px(width / 2.0)).bg(color);
  h_flex().flex_none().gap(px(width)).child(bar()).child(bar())
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A display whose menu bar takes the top 30 points.
  fn area(width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(0.0), px(30.0)), size(px(width), px(height)))
  }

  #[test]
  fn a_panel_never_dragged_hangs_top_center() {
    let bounds = panel_bounds(area(1440.0, 870.0), None, EXPANDED);
    assert_eq!(bounds.center().x, px(720.0));
    assert_eq!(bounds.top(), px(30.0 + TOP_GAP));
  }

  #[test]
  fn chat_moves_a_low_panel_up_only_as_far_as_it_needs() {
    let low = point(px(200.0), px(700.0));
    assert_eq!(panel_bounds(area(1440.0, 870.0), Some(low), EXPANDED).origin, low);
    let chat = panel_bounds(area(1440.0, 870.0), Some(low), CHAT_HEIGHT);
    assert_eq!(chat.origin, point(low.x, px(900.0 - CHAT_HEIGHT)));
  }

  #[test]
  fn a_panel_dragged_past_the_sides_comes_back_whole() {
    let left = panel_bounds(area(1440.0, 870.0), Some(point(px(-400.0), px(100.0))), EXPANDED);
    assert_eq!(left.left() + px(SHADOW_ROOM), px(0.0));
    let right = panel_bounds(area(1440.0, 870.0), Some(point(px(1300.0), px(100.0))), EXPANDED);
    assert_eq!(right.right() - px(SHADOW_ROOM), px(1440.0));
  }

  #[test]
  fn the_top_row_stays_reachable_on_a_display_shorter_than_the_panel() {
    let bounds = panel_bounds(area(1440.0, 400.0), Some(point(px(200.0), px(300.0))), CHAT_HEIGHT);
    assert_eq!(bounds.top(), px(30.0));
  }
}
