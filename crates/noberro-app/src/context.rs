//! The Context window: what the model holds of the conversation, as the session describes it in Markdown, read-only
//! in the editor the Instructions page uses. It shows a snapshot, taken when it opens and on Refresh, not the
//! conversation as it goes on.

use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Theme, h_flex, v_flex};
use gpui_kit::{
  AnyWindowHandle, App, AppContext as _, Bounds, ClipboardItem, Context, Entity, Global, IntoElement,
  ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, TitlebarOptions, WeakEntity, Window,
  WindowBounds, WindowKind, WindowOptions, div, px, relative, size,
};

use crate::app::AppModel;
use crate::settings::ui::{self, Tone};

/// The window's title.
const TITLE: &str = "Context";
/// The window's size when it opens, for reading prose, and the smallest it gets.
const WIDTH: f32 = 720.0;
const HEIGHT: f32 = 640.0;
const MIN_WIDTH: f32 = 480.0;
const MIN_HEIGHT: f32 = 320.0;
/// The line shown instead of an empty text.
const NOTHING_YET: &str = "Nothing to show yet.";

/// The open Context window, if any.
#[derive(Default)]
struct OpenWindow {
  window: Option<(AnyWindowHandle, WeakEntity<ContextView>)>,
  opening: bool,
}

impl Global for OpenWindow {}

/// Opens the Context window, or brings the open one forward and reads the context again, and the app with it.
pub fn open(model: Entity<AppModel>, cx: &mut App) {
  cx.activate(true);
  // Deferred: the caller may be updating the model, which the window reads as it builds.
  cx.defer(move |cx| {
    let open = cx.default_global::<OpenWindow>();
    if open.opening {
      return;
    }
    if let Some((handle, view)) = open.window.clone() {
      let shown = handle.update(cx, |_, window, cx| {
        window.activate_window();
        if let Some(view) = view.upgrade() {
          view.update(cx, |view, cx| view.load(window, cx));
        }
      });
      if shown.is_ok() {
        return;
      }
    }
    cx.default_global::<OpenWindow>().opening = true;
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(WIDTH), px(HEIGHT)),
        cx,
      ))),
      titlebar: Some(TitlebarOptions {
        title: Some(TITLE.into()),
        ..TitlebarOptions::default()
      }),
      focus: true,
      show: true,
      kind: WindowKind::Normal,
      is_resizable: true,
      is_minimizable: true,
      window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
      app_id: Some("git.felipefdl.noberro".to_owned()),
      ..WindowOptions::default()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
      cx.new(|cx| ContextView::new(model, window, cx))
    });
    cx.spawn(async move |cx| {
      let opened = opening.await;
      cx.update(|cx| {
        let open = cx.default_global::<OpenWindow>();
        open.opening = false;
        match opened {
          Ok((handle, view)) => open.window = Some((handle, view.downgrade())),
          Err(error) => tracing::warn!(%error, "could not open the context window"),
        }
      });
    })
    .detach();
  });
}

/// Whether `text` has anything to show; otherwise the window shows [`NOTHING_YET`].
fn has_text(text: &str) -> bool {
  !text.trim().is_empty()
}

/// Where the snapshot stands, for the line beside the buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
  Loading,
  /// Read at this local time.
  Read(String),
  Copied,
}

/// The window's content.
pub struct ContextView {
  model: Entity<AppModel>,
  text: Entity<EditorState>,
  /// The snapshot as read, so Copy takes exactly it.
  snapshot: String,
  status: Status,
  load: Option<Task<()>>,
  _subscriptions: Vec<Subscription>,
}

impl ContextView {
  fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    // The kit starts in light mode: follow the system, now and when it changes.
    Theme::sync_system_appearance(Some(window), cx);
    let subscriptions =
      vec![cx.observe_window_appearance(window, |_, window, cx| Theme::sync_system_appearance(Some(window), cx))];
    let text = cx.new(|cx| {
      EditorState::new(window, cx)
        .language("markdown")
        .line_number(false)
        .folding(false)
        .soft_wrap(true)
    });
    let mut view = Self {
      model,
      text,
      snapshot: String::new(),
      status: Status::Loading,
      load: None,
      _subscriptions: subscriptions,
    };
    view.load(window, cx);
    view
  }

  /// Reads the context again on tokio and shows it when it arrives.
  fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
    self.status = Status::Loading;
    cx.notify();
    let reading = self.model.read(cx).controller().context();
    self.load = Some(cx.spawn_in(window, async move |view, cx| {
      let text = reading.await.unwrap_or_default();
      let _ = view.update_in(cx, |view, window, cx| {
        view
          .text
          .update(cx, |state, cx| state.set_value(text.clone(), window, cx));
        view.snapshot = text;
        view.status = Status::Read(jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string());
        cx.notify();
      });
    }));
  }

  fn copy(&mut self, cx: &mut Context<Self>) {
    cx.write_to_clipboard(ClipboardItem::new_string(self.snapshot.clone()));
    self.status = Status::Copied;
    cx.notify();
  }
}

impl Render for ContextView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let shown = has_text(&self.snapshot);
    let status: SharedString = match &self.status {
      Status::Loading => "Reading what the model holds...".into(),
      Status::Read(at) => format!("As of {at}. Refresh to read it again.").into(),
      Status::Copied => "Copied to the clipboard.".into(),
    };
    let refresh = ui::button("context-refresh", "Refresh")
      .disabled(self.status == Status::Loading)
      .on_click(cx.listener(|view, _, window, cx| view.load(window, cx)));
    let copy = ui::button("context-copy", "Copy")
      .disabled(!shown)
      .on_click(cx.listener(|view, _, _, cx| view.copy(cx)));
    let bar = h_flex()
      .flex_none()
      .px_4()
      .py_2p5()
      .gap_4()
      .items_center()
      .border_b_1()
      .border_color(cx.theme().border)
      .child(div().flex_1().min_w_0().child(ui::status(status, Tone::Muted, cx)))
      .child(h_flex().flex_none().gap_2().child(refresh).child(copy));
    let body = if shown {
      div()
        .flex_1()
        .min_h_0()
        .px_2()
        .py_1()
        .text_sm()
        .font_family(cx.theme().mono_font_family.clone())
        .child(
          Editor::new(&self.text)
            .readonly(true)
            .bordered(false)
            .aria_label(TITLE)
            .h(relative(1.0)),
        )
    } else {
      div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(if self.status == Status::Loading {
          ""
        } else {
          NOTHING_YET
        })
    };
    v_flex()
      .size_full()
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .child(bar)
      .child(body)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn blank_text_shows_the_nothing_yet_line() {
    assert!(!has_text(""));
    assert!(!has_text("  \n\t\n"));
    assert!(has_text("# What the model holds\n"));
  }
}
