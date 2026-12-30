//! The profile switcher owns neither focus nor the voice panel's window.

use std::time::Duration;

use gpui_kit::base::Root;
use gpui_kit::component::{StyledExt as _, h_flex, v_flex};
use gpui_kit::{
  AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Task, WeakEntity,
  Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, size, transparent_white,
};

use super::{AppModel, Hud, Palette, PanelShape, SHADOW_ROOM, platform, surface};

const SLOT: f32 = 148.0;
const ROW: f32 = 34.0;
const PADDING: f32 = 8.0;
const COLUMNS: usize = 4;

pub(super) struct Flash {
  count: usize,
  _lifetime: Entity<()>,
  dismiss: Task<()>,
}

struct Switcher {
  model: WeakEntity<AppModel>,
  shape: PanelShape,
}

impl Hud {
  pub fn show_profiles(&mut self, count: usize, cx: &mut Context<Self>) {
    let dismiss = cx.spawn(async move |hud, cx| {
      cx.background_executor().timer(Duration::from_millis(1500)).await;
      let _ = hud.update(cx, |hud, _| hud.profile_float = None);
    });
    if let Some(flash) = &mut self.profile_float
      && flash.count == count
    {
      flash.dismiss = dismiss;
      return;
    }
    let Some(display) = self
      .panel_place
      .and_then(|(id, _)| cx.find_display(id))
      .or_else(|| cx.primary_display())
    else {
      return;
    };
    let center = display.visible_bounds().center();
    let columns = u16::try_from(count.min(COLUMNS)).unwrap_or_default();
    let rows = u16::try_from(count.div_ceil(COLUMNS)).unwrap_or(u16::MAX);
    let shape = PanelShape {
      width: f32::from(columns).mul_add(SLOT, 2.0 * (PADDING + 1.0)),
      height: f32::from(rows).mul_add(ROW, 2.0 * (PADDING + 1.0)),
      x: SHADOW_ROOM,
      y: 0.0,
      radius: 16.0,
    };
    let width = px(SHADOW_ROOM.mul_add(2.0, shape.width));
    let height = px(shape.height);
    let bounds = Bounds::new(
      point(center.x - width / 2.0, center.y - height / 2.0),
      size(width, height + px(SHADOW_ROOM)),
    );
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(bounds)),
      display_id: Some(display.id()),
      titlebar: None,
      focus: false,
      is_movable: false,
      is_resizable: false,
      is_minimizable: false,
      kind: WindowKind::PopUp,
      window_background: WindowBackgroundAppearance::Transparent,
      ..WindowOptions::default()
    };
    let lifetime = cx.new(|_| ());
    let source = lifetime.clone();
    let model = self.model.clone();
    let opening = cx.open_window(options, move |popup, cx| {
      platform::floating_overlay(popup, false);
      cx.observe_release_in(&source, popup, |(), popup, _| popup.remove_window())
        .detach();
      let view = cx.new(|cx: &mut Context<Switcher>| {
        if let Some(app) = model.upgrade() {
          cx.observe(&app, |_, _, cx| cx.notify()).detach();
        }
        Switcher { model, shape }
      });
      cx.new(|cx| Root::new(view, popup, cx).bg(transparent_white()))
    });
    cx.spawn(async move |_, _| {
      if let Err(error) = opening.await {
        tracing::warn!(%error, "could not open the profile switcher");
      }
    })
    .detach();
    self.profile_float = Some(Flash {
      count,
      _lifetime: lifetime,
      dismiss,
    });
  }
}

impl Render for Switcher {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let palette = Palette::new(window.appearance(), true);
    let mut rows = v_flex().p(px(PADDING));
    if let Some(model) = self.model.upgrade() {
      let config = model.read(cx).config();
      for profiles in config.profiles.chunks(COLUMNS) {
        rows = rows.child(h_flex().children(profiles.iter().map(|profile| {
          let mut slot = h_flex().w(px(SLOT)).h(px(ROW)).px_2().justify_center().rounded(px(9.0));
          if config.active().is_some_and(|active| profile.id == active.id) {
            slot = slot
              .bg(palette.speaking.opacity(0.15))
              .text_color(palette.speaking)
              .font_semibold();
          }
          slot.child(div().min_w_0().truncate().text_sm().child(profile.name.clone()))
        })));
      }
    }
    surface(self.shape, &palette).child(rows)
  }
}
