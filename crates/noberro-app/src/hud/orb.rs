//! Parked chat. A press can either move the window or restore the panel, never both.

mod caption;

use gpui_kit::assets::IconName;
use gpui_kit::base::GlobalState;
use gpui_kit::component::{Icon, box_shadow, h_flex};
use gpui_kit::{
  ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
  ParentElement as _, Pixels, Point, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
  WeakEntity, Window, hsla, prelude::FluentBuilder as _, px,
};

use self::caption::FloatingCaption;
use super::{Hud, Palette, Voice, voice};
use crate::chat::waveform;
use crate::platform;
use crate::state::AppState;

/// The transparent window includes five points around the button for the shadow and microphone badge.
pub(super) const SIDE: f32 = 56.0;

pub(super) struct Orb {
  state: Entity<AppState>,
  hud: WeakEntity<Hud>,
  press: Option<Point<Pixels>>,
  accessibility: platform::Accessibility,
  caption: Option<FloatingCaption>,
  _observe: [Subscription; 2],
}

impl Orb {
  pub(super) fn new(
    state: Entity<AppState>,
    hud: WeakEntity<Hud>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    platform::floating_overlay(window, true);
    let observe = cx.observe_in(&state, window, |orb, _, window, cx| {
      orb.sync_caption(window, cx);
      cx.notify();
    });
    let moved = cx.observe_window_bounds(window, |orb, window, cx| {
      if let Some(caption) = &orb.caption {
        caption.follow(window, cx);
      }
    });
    let mut orb = Self {
      state,
      hud,
      press: None,
      accessibility: platform::accessibility(),
      caption: None,
      _observe: [observe, moved],
    };
    orb.sync_caption(window, cx);
    orb
  }
}

impl Render for Orb {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let state = self.state.read(cx);
    let level = match voice(state) {
      _ if self.accessibility.reduce_motion => 0.0,
      Voice::Person => state.input_level,
      Voice::Assistant => state.output_level,
      _ => 0.0,
    };
    let palette = Palette::new(window.appearance(), true);
    let surface = palette.surface.alpha(if self.accessibility.reduce_transparency {
      1.0
    } else {
      0.90
    });
    let ink = palette.text.opacity(0.74);
    let button = h_flex()
      .id("restore-chat")
      .role(Role::Button)
      .aria_label("Restore chat")
      .focusable()
      .tab_stop(true)
      .cursor_pointer()
      .size(px(SIDE - 10.0))
      .justify_center()
      .rounded_full()
      .shadow(vec![box_shadow(
        px(0.0),
        px(1.0),
        px(4.0),
        px(0.0),
        hsla(0.0, 0.0, 0.0, palette.shadow),
      )])
      .border_1()
      .border_color(palette.edge)
      .bg(surface)
      .hover(move |style| style.bg(palette.surface).border_color(palette.dim.opacity(0.5)))
      .focus_visible(move |style| style.border_2().border_color(palette.text))
      .child(waveform(level.mul_add(3.0, 19.0), ink))
      .when(state.phase.is_active(), |button| {
        let (icon, status) = if state.muted {
          (IconName::MicOff, "Microphone muted")
        } else {
          (IconName::Mic, "Voice is active")
        };
        button.aria_description(status).child(
          h_flex()
            .absolute()
            .right(px(-3.0))
            .bottom(px(-3.0))
            .size(px(18.0))
            .justify_center()
            .rounded_full()
            .bg(palette.surface)
            .border_1()
            .border_color(palette.edge)
            .child(Icon::new(icon).size(px(12.0)).text_color(palette.text)),
        )
      })
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(|orb, event: &MouseDownEvent, _, cx| {
          GlobalState::suppress_text_selection(cx);
          orb.press = Some(event.position);
        }),
      )
      .on_mouse_up_out(MouseButton::Left, cx.listener(|orb, _, _, _| orb.press = None))
      .on_mouse_move(cx.listener(|orb, event: &MouseMoveEvent, window, _| {
        if event.pressed_button == Some(MouseButton::Left)
          && let Some(start) = orb.press
          && (event.position - start).magnitude() > 3.0
        {
          // The native move loop may consume the release or deliver it over the button.
          orb.press = None;
          window.start_window_move();
        }
      }))
      .on_click(cx.listener(|orb, event: &ClickEvent, _, cx| {
        if matches!(event, ClickEvent::Mouse(_)) && orb.press.take().is_none() {
          return;
        }
        let hud = orb.hud.clone();
        cx.defer(move |cx| {
          let _ = hud.update(cx, Hud::restore);
        });
      }));
    h_flex().size_full().justify_center().child(button)
  }
}
