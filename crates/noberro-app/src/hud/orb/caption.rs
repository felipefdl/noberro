//! A separate, click-through popup keeps the orb's drag area independent of the words below it.

use std::time::Instant;

use gpui_kit::base::Root;
use gpui_kit::component::{StyledExt as _, box_shadow};
use gpui_kit::{
  Anchor, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Pixels,
  Render, SharedString, Styled as _, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
  anchored, div, hsla, point, px, size, transparent_white,
};

use super::{Orb, Palette, platform};

pub(super) struct FloatingCaption {
  line: Entity<Line>,
  expires: Instant,
  _dismiss: Task<()>,
}

struct Line {
  text: SharedString,
  anchor: Pixels,
  window: Option<AnyWindowHandle>,
}

impl Orb {
  pub(super) fn sync_caption(&mut self, window: &Window, cx: &mut Context<Self>) {
    let Some((text, expires)) = self.state.read(cx).orb_caption(Instant::now()) else {
      self.caption = None;
      return;
    };
    if let Some(caption) = &mut self.caption {
      if caption.expires != expires {
        caption.expires = expires;
        let text = SharedString::from(text.to_owned());
        caption.line.update(cx, |line, cx| {
          line.text = text;
          cx.notify();
        });
      }
      return;
    }
    let text = SharedString::from(text.to_owned());
    let Some(display) = window.display(cx) else { return };
    let orb = window.bounds();
    let bounds = placement(orb, display.visible_bounds());
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(bounds)),
      display_id: Some(display.id()),
      kind: WindowKind::PopUp,
      window_background: WindowBackgroundAppearance::Transparent,
      titlebar: None,
      focus: false,
      is_movable: false,
      is_resizable: false,
      is_minimizable: false,
      ..WindowOptions::default()
    };
    let line = cx.new(|_| Line {
      text,
      anchor: orb.center().x - bounds.left(),
      window: None,
    });
    let source = line.clone();
    let opening = cx.open_window(options, move |popup, cx| {
      platform::floating_overlay(popup, false);
      source.update(cx, |line, _| line.window = Some(popup.window_handle()));
      // Only the orb retains the source. Restoring chat or reaching silence releases it.
      cx.observe_release_in(&source, popup, |_, popup, _| popup.remove_window())
        .detach();
      let view = cx.new(|cx: &mut Context<Subtitle>| {
        cx.observe(&source, |view, source, cx| {
          *view = Subtitle::new(source.read(cx));
          cx.notify();
        })
        .detach();
        Subtitle::new(source.read(cx))
      });
      cx.new(|cx| Root::new(view, popup, cx).bg(transparent_white()))
    });
    let dismiss = cx.spawn(async move |orb, cx| {
      if let Err(error) = opening.await {
        tracing::warn!(%error, "could not open the orb caption");
      }
      // New words move the deadline without restarting the timer on every syllable.
      let mut deadline = expires;
      loop {
        cx.background_executor()
          .timer(deadline.saturating_duration_since(Instant::now()))
          .await;
        let Ok(Some(next)) = orb.update(cx, |orb, _| {
          let next = orb.caption.as_ref()?.expires;
          if next > Instant::now() {
            return Some(next);
          }
          orb.caption = None;
          None
        }) else {
          break;
        };
        deadline = next;
      }
    });
    self.caption = Some(FloatingCaption {
      line,
      expires,
      _dismiss: dismiss,
    });
  }
}

impl FloatingCaption {
  pub(super) fn follow(&self, orb: &Window, cx: &mut App) {
    if let Some(handle) = self.line.read(cx).window
      && let Some(display) = orb.display(cx)
    {
      let anchor = orb.bounds();
      let offset = placement(anchor, display.visible_bounds()).origin - anchor.origin;
      let x = anchor.size.width / 2.0 - offset.x;
      if self.line.read(cx).anchor != x {
        self.line.update(cx, |line, cx| {
          line.anchor = x;
          cx.notify();
        });
      }
      let _ = handle.update(cx, |_, popup, _| platform::move_caption(orb, popup, offset));
    }
  }
}

fn placement(orb: Bounds<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
  let size = size(px(320.0).min(area.size.width), px(64.0));
  let x = (orb.center().x - size.width / 2.0).clamp(area.left(), area.right() - size.width);
  let y = if orb.bottom() + size.height <= area.bottom() {
    orb.bottom()
  } else {
    orb.top() - size.height
  };
  Bounds::new(point(x, y), size)
}

struct Subtitle {
  text: SharedString,
  anchor: Pixels,
}

impl Subtitle {
  fn new(line: &Line) -> Self {
    Self {
      text: line.text.clone(),
      anchor: line.anchor,
    }
  }
}

impl Render for Subtitle {
  fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let palette = Palette::new(window.appearance(), true);
    anchored()
      .anchor(Anchor::TopCenter)
      .position(point(self.anchor, px(5.0)))
      .snap_to_window_with_margin(px(5.0))
      .child(
        div()
          .max_w(px(308.0))
          .px(px(12.0))
          .py(px(7.0))
          .rounded(px(14.0))
          .border_1()
          .border_color(palette.edge)
          .bg(palette.surface)
          .shadow(vec![box_shadow(
            px(0.0),
            px(1.0),
            px(4.0),
            px(0.0),
            hsla(0.0, 0.0, 0.0, palette.shadow),
          )])
          .text_color(palette.text)
          .text_size(px(14.0))
          .line_height(px(19.0))
          .text_center()
          .font_medium()
          .line_clamp(2)
          .child(self.text.clone()),
      )
  }
}
