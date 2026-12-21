//! One regular window per view type. The floating panel has its own lifecycle.

use gpui_kit::component::{ActiveTheme as _, Theme, TitleBar};
use gpui_kit::{
  AnyWindowHandle, App, AppContext as _, Bounds, Context, Global, Hsla, Render, WeakEntity, Window, WindowBounds,
  WindowKind, WindowOptions, px, rgb, size,
};

#[derive(Default)]
enum OpenWindow<V> {
  #[default]
  Closed,
  Opening,
  Open(AnyWindowHandle, WeakEntity<V>),
}

impl<V: 'static> Global for OpenWindow<V> {}

pub fn accent(cx: &App) -> Hsla {
  cx.theme().primary
}

/// The floating panel can be visible before any window has synced the Kit theme.
pub fn accent_for_dark(dark: bool) -> Hsla {
  rgb(if dark { 0x005c_c492 } else { 0x001f_6446 }).into()
}

pub fn sync_appearance(window: &mut Window, cx: &mut App) {
  let mode = window.appearance().into();
  if cx.theme().mode != mode {
    Theme::change(mode, Some(window), cx);
  }
  let green = accent_for_dark(cx.theme().is_dark());
  if cx.theme().primary == green {
    return;
  }
  // Kit resolves button tokens separately from the generic palette.
  Theme::update(cx, |theme| {
    let ink = theme.background;
    theme.primary = green;
    theme.primary_foreground = ink;
    theme.primary_hover = green.blend(theme.foreground.opacity(0.10));
    theme.primary_active = green.blend(theme.foreground.opacity(0.20));
    theme.button_primary = green;
    theme.button_primary_foreground = ink;
    theme.button_primary_hover = theme.primary_hover;
    theme.button_primary_active = theme.primary_active;
    theme.ring = green;
    theme.sidebar_accent = theme.sidebar.blend(green.opacity(0.12));
    theme.sidebar_accent_foreground = green;
  });
}

/// Brings the existing window forward and runs `activate`, or creates it with `build`.
pub fn open<V: Render>(
  title: &'static str,
  (width, height): (f32, f32),
  (min_width, min_height): (f32, f32),
  cx: &mut App,
  build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
  activate: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
  cx.activate(true);
  // The caller may be updating the app model, which the window reads as it builds.
  cx.defer(move |cx| {
    match cx.default_global::<OpenWindow<V>>() {
      OpenWindow::Opening => return,
      OpenWindow::Open(handle, view) => {
        let (handle, view) = (*handle, view.clone());
        if handle
          .update(cx, |_, window, cx| {
            window.activate_window();
            if let Some(view) = view.upgrade() {
              view.update(cx, |view, cx| activate(view, window, cx));
            }
          })
          .is_ok()
        {
          return;
        }
      }
      OpenWindow::Closed => {}
    }
    cx.set_global(OpenWindow::<V>::Opening);
    let mut chrome = TitleBar::window_options();
    if let Some(bar) = &mut chrome.titlebar {
      bar.title = Some(title.into());
    }
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(width), px(height)),
        cx,
      ))),
      focus: true,
      show: true,
      kind: WindowKind::Normal,
      is_resizable: true,
      is_minimizable: true,
      window_min_size: Some(size(px(min_width), px(min_height))),
      app_id: Some("git.felipefdl.noberro".to_owned()),
      ..chrome
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| build(window, cx)));
    cx.spawn(async move |cx| {
      let opened = match opening.await {
        Ok((handle, view)) => OpenWindow::Open(handle, view.downgrade()),
        Err(error) => {
          tracing::warn!(%error, title, "could not open the window");
          OpenWindow::Closed
        }
      };
      cx.update(|cx| cx.set_global(opened));
    })
    .detach();
  });
}
