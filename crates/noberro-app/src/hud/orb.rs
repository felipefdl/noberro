//! Parked chat. A press can either move the window or toggle voice, never both.

mod caption;
mod motion;

use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::GlobalState;
use gpui_kit::component::{Icon, box_shadow, h_flex};
use gpui_kit::{
  ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
  ParentElement as _, Pixels, Point, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
  WeakEntity, Window, div, hsla, px,
};

use self::caption::FloatingCaption;
use self::motion::{Motion, SCALE};
use super::{Palette, Voice, pause_mark, voice, voice_color};
use crate::app::AppModel;
use crate::platform;
use crate::state::AppState;

/// The transparent window includes five points around the button for the shadow and the return badge.
pub(super) const SIDE: f32 = 56.0;

pub(super) struct Orb {
  state: Entity<AppState>,
  model: WeakEntity<AppModel>,
  press: Option<Point<Pixels>>,
  accessibility: platform::Accessibility,
  motion: Motion,
  caption: Option<FloatingCaption>,
  _observe: [Subscription; 2],
}

impl Orb {
  pub(super) fn new(
    state: Entity<AppState>,
    model: WeakEntity<AppModel>,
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
      model,
      press: None,
      accessibility: platform::accessibility(),
      motion: Motion::default(),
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
    let active = state.phase.is_active();
    let muted = active && state.muted;
    let voice = voice(state);
    let level = match voice {
      _ if muted || self.accessibility.reduce_motion => 0.0,
      Voice::Person => state.input_level,
      Voice::Assistant => state.output_level,
      _ => 0.0,
    };
    let (heights, moving) = self.motion.step(level, Instant::now());
    if moving {
      window.request_animation_frame();
    }
    let palette = Palette::new(window.appearance(), true);
    let surface = palette.surface.alpha(if self.accessibility.reduce_transparency {
      1.0
    } else {
      0.90
    });
    let ink = voice_color(state, voice, &palette);
    // The mark stays centered: only the bar heights change with speech. A muted microphone replaces the bars, in the
    // color they would have, and so does a pause mark while the connection rests.
    let mark = if muted {
      h_flex().child(Icon::new(IconName::MicOff).size(px(18.0)).text_color(ink))
    } else if state.resting() {
      pause_mark(14.0, palette.dim)
    } else {
      h_flex().gap(px(54.0 * SCALE)).children(
        heights
          .into_iter()
          .map(|height| div().w(px(64.0 * SCALE)).h(px(height)).rounded_full().bg(ink)),
      )
    };
    let button = h_flex()
      .id("orb-voice")
      .role(Role::Button)
      .aria_label(match (active, muted) {
        (true, true) => "End voice, microphone muted",
        (true, false) => "End voice",
        (false, _) => "Talk",
      })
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
      .child(mark)
      .on_mouse_down(MouseButton::Right, cx.listener(Self::show_menu))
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
        if event.click_count() == 1 {
          let _ = orb.model.update(cx, |model, cx| model.toggle(cx));
        }
      }));
    // Siblings, not nested buttons: the return badge must never drag the orb or toggle voice.
    h_flex()
      .size_full()
      .justify_center()
      .child(button)
      .child(Self::return_button(&palette, cx))
  }
}

impl Orb {
  fn show_menu(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    self.press = None;
    let _ = self.model.update(cx, |model, cx| model.show_orb_menu(window, cx));
  }

  fn return_button(palette: &Palette, cx: &Context<Self>) -> impl IntoElement {
    let ink = palette.text;
    h_flex()
      .id("orb-return")
      .absolute()
      .right_0()
      .bottom_0()
      .size(px(24.0))
      .justify_center()
      .occlude()
      .role(Role::Button)
      .aria_label("Expand to panel")
      .focusable()
      .tab_stop(true)
      .cursor_pointer()
      .rounded_full()
      .focus_visible(move |style| style.border_2().border_color(ink))
      .child(
        h_flex()
          .size(px(18.0))
          .justify_center()
          .rounded_full()
          .bg(palette.surface)
          .border_1()
          .border_color(palette.edge)
          .child(Icon::new(IconName::PanelTop).size(px(11.0)).text_color(palette.text)),
      )
      .on_mouse_down(MouseButton::Right, cx.listener(Self::show_menu))
      .on_click(cx.listener(|orb, event: &ClickEvent, _, cx| {
        if event.click_count() == 1 {
          let _ = orb.model.update(cx, |model, cx| model.restore_panel(cx));
        }
      }))
  }
}
