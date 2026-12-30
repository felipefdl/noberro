//! The Context window: what the model holds of the conversation, as the session describes it in Markdown, read-only
//! in the editor the Instructions page uses. It shows a snapshot, taken when it opens and on Refresh, not the
//! conversation as it goes on.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::{
  App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render,
  SharedString, Styled as _, Subscription, Task, Window, div, relative,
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

/// Opens the Context window, or brings the open one forward and reads the context again.
pub fn open(model: Entity<AppModel>, cx: &mut App) {
  crate::window::open(
    TITLE,
    (WIDTH, HEIGHT),
    (MIN_WIDTH, MIN_HEIGHT),
    cx,
    move |window, cx| ContextView::new(model, window, cx),
    |view, window, cx| view.load(window, cx),
  );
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
  _resets: Task<()>,
  _subscriptions: Vec<Subscription>,
}

impl ContextView {
  fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    crate::window::sync_appearance(window, cx);
    let subscriptions =
      vec![cx.observe_window_appearance(window, |_, window, cx| crate::window::sync_appearance(window, cx))];
    let text = cx.new(|cx| {
      EditorState::new(window, cx)
        .language("markdown")
        .line_number(false)
        .folding(false)
        .soft_wrap(true)
    });
    // A snapshot can stay open across a reset on another device. Drop it when the whole transcript is replaced,
    // even if a new message followed the reset before the main thread saw it.
    let mut chat = model.read(cx).controller().chat_state();
    let mut last = chat.borrow_and_update().lines.last().map(|line| line.id);
    let resets = cx.spawn_in(window, async move |this, cx| {
      while let Ok(switched) = chat.changed().await {
        let replaced = {
          let state = chat.borrow_and_update();
          let replaced = switched || last.is_some_and(|id| state.lines.first().is_none_or(|line| line.id > id));
          last = state.lines.last().map(|line| line.id);
          replaced
        };
        if replaced {
          let _ = this.update_in(cx, |view, window, cx| {
            view.snapshot.clear();
            view.text.update(cx, |editor, cx| editor.set_value("", window, cx));
            view.load(window, cx);
          });
        }
      }
    });
    let mut view = Self {
      model,
      text,
      snapshot: String::new(),
      status: Status::Loading,
      load: None,
      _resets: resets,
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
      Status::Read(at) => format!("As of {at}").into(),
      Status::Copied => "Copied to the clipboard.".into(),
    };
    let refresh = Button::new("context-refresh")
      .icon(IconName::RefreshCw)
      .ghost()
      .small()
      .tooltip("Refresh")
      .accessibility_label("Refresh")
      .disabled(self.status == Status::Loading)
      .on_click(cx.listener(|view, _, window, cx| view.load(window, cx)));
    let copy = Button::new("context-copy")
      .icon(IconName::Copy)
      .ghost()
      .small()
      .tooltip("Copy context")
      .accessibility_label("Copy context")
      .disabled(!shown)
      .on_click(cx.listener(|view, _, _, cx| view.copy(cx)));
    let bar = TitleBar::new().bg(cx.theme().background).child(
      h_flex()
        .w_full()
        .pr_2()
        .gap_2()
        .items_center()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(TITLE))
        .child(div().flex_1().min_w_0().child(ui::status(status, Tone::Muted, cx)))
        .child(refresh)
        .child(copy),
    );
    let body = if shown {
      div()
        .flex_1()
        .min_h_0()
        .px_4()
        .py_3()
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
      v_flex()
        .flex_1()
        .gap_3()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(
          Icon::new(IconName::BookOpen)
            .size_6()
            .text_color(crate::window::accent(cx)),
        )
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
