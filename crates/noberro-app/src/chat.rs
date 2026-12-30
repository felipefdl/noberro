//! The floating panel's transcript and composer. Collapsing the panel leaves the conversation intact.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::bubble::{Bubble, BubbleContent, BubbleVariant};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
  InputEvent, InputGroup, InputGroupAddon, InputGroupAddonAlignment, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::message::{Message, MessageAlignment, MessageContent};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::{MarkdownExtensions, TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, FocusableExt as _, Rope, RopeExt as _, h_flex, v_flex};
use gpui_kit::http_client::Url;
use gpui_kit::{
  Anchor, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla, ImageCacheError, ImageSource,
  InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
  StyleRefinement, Styled as _, Subscription, Task, Text, Window, div, linear_color_stop, linear_gradient, px, rems,
  rgb,
};
use noberro_session::{CHAT_TEXT_BYTES, ChatState, Role, TranscriptLine};

use crate::app::AppModel;
use crate::settings;
use crate::settings::ui::{self, Tone};
use crate::window::{accent, sync_appearance};

/// The app owns the draft so collapsing chat during a send cannot discard a rejected message.
/// Rope snapshots share the input's backing storage; the actor needs a string only on submit.
#[derive(Default)]
pub struct Draft {
  text: Rope,
  pending: Option<Rope>,
  error: Option<String>,
}

impl Draft {
  fn edit(&mut self, text: &Rope) {
    self.text.clone_from(text);
    self.error = None;
  }

  fn can_send(&self, busy: bool) -> bool {
    !busy
      && self.pending.is_none()
      && self.text.len() <= CHAT_TEXT_BYTES
      && self.text.chars().any(|ch| !ch.is_whitespace())
  }

  fn submit(&mut self, busy: bool) -> Option<String> {
    if !self.can_send(busy) {
      return None;
    }
    self.pending = Some(self.text.clone());
    self.error = None;
    Some(self.text.to_string())
  }

  fn finish(&mut self, result: Result<(), String>) {
    let sent = self.pending.take();
    self.error = result.err();
    if self.error.is_none() && sent.as_ref() == Some(&self.text) {
      self.text = Rope::new();
    }
  }

  fn status(&self, state: &ChatState, tool: Option<&str>) -> Option<(SharedString, Tone)> {
    if self.text.len() > CHAT_TEXT_BYTES {
      return Some((
        format!("Message is {} bytes. Limit: {CHAT_TEXT_BYTES} bytes.", self.text.len()).into(),
        Tone::Bad,
      ));
    }
    if let Some(error) = self.error.as_ref().or(state.error.as_ref()) {
      return Some((error.clone().into(), Tone::Bad));
    }
    let text: SharedString = if self.pending.is_some() {
      "Sending...".into()
    } else if state.busy {
      tool.map_or_else(|| "Noberro is replying...".into(), |name| name.to_owned().into())
    } else {
      return None;
    };
    Some((text, Tone::Muted))
  }
}

pub struct ChatView {
  model: Entity<AppModel>,
  pub(super) draft: Entity<Draft>,
  input: Entity<TextareaState>,
  state: ChatState,
  scroller: Entity<MessageScrollerState>,
  tool: Option<String>,
  /// A banner without its own transcript line (notifications and speech) uses the composer's status slot.
  preview: Option<u64>,
  _updates: Task<()>,
  _subscriptions: Vec<Subscription>,
}

impl ChatView {
  pub(crate) fn new(
    model: Entity<AppModel>,
    draft: Entity<Draft>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    sync_appearance(window, cx);
    let input = cx.new(|cx| {
      let mut input = TextareaState::new(window, cx)
        .placeholder("Message Noberro")
        .submit_on_enter(true);
      let text = &draft.read(cx).text;
      if text.len() != 0 {
        let end = text.offset_to_position(text.len());
        input.set_value(text.to_string(), window, cx);
        input.set_cursor_position(end, window, cx);
      }
      input
    });
    let app_state = model.read(cx).state().clone();
    let mut updates = model.read(cx).controller().chat_state();
    let state = updates.borrow_and_update().clone();
    let scroller = cx.new(|cx| MessageScrollerState::new(state.lines.len(), cx));
    let subscriptions = vec![
      cx.observe_window_appearance(window, |_, window, cx| sync_appearance(window, cx)),
      cx.observe(&app_state, |view, state, cx| {
        // Ignore microphone levels and usage ticks, which belong only to the panel.
        let state = state.read(cx);
        let expired = view.preview.is_some_and(|id| state.notification(id).is_none());
        let tool_changed = view.tool != state.tool;
        if expired {
          view.preview = None;
        }
        if tool_changed {
          view.tool.clone_from(&state.tool);
        }
        if expired || tool_changed {
          cx.notify();
        }
      }),
      cx.subscribe_in(
        &input,
        window,
        |view, input, event: &InputEvent, window, cx| match event {
          InputEvent::Change => {
            view.draft.update(cx, |draft, cx| draft.edit(input.read(cx).text()));
            cx.notify();
          }
          InputEvent::PressEnter { shift: false, .. } => view.send(window, cx),
          _ => {}
        },
      ),
      cx.observe_in(&draft, window, |view, draft, window, cx| {
        // Only admission notifies. Never replace the field or move its caret while the person is editing.
        if draft.read(cx).text.len() == 0 && view.input.read(cx).text().len() != 0 {
          view.input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if draft.read(cx).error.is_none() {
          view.scroller.update(cx, MessageScrollerState::scroll_to_end);
        }
        cx.notify();
      }),
    ];
    let mut view = Self {
      model,
      draft,
      input,
      state,
      scroller,
      preview: None,
      tool: app_state.read(cx).tool.clone(),
      _updates: cx.spawn(async move |this, cx| {
        while let Ok(switched) = updates.changed().await {
          let state = updates.borrow_and_update().clone();
          if this
            .update(cx, |view, cx| {
              if switched {
                view.preview = None;
                view.state = ChatState::default();
              }
              view.receive(state, cx);
            })
            .is_err()
          {
            break;
          }
        }
      }),
      _subscriptions: subscriptions,
    };
    view.focus(window, cx);
    view
  }

  pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.preview = self.model.update(cx, AppModel::chat_opened);
    self.reveal_update(cx);
    cx.notify();
    self.input.update(cx, |input, cx| input.focus(window, cx));
  }

  fn reveal_update(&mut self, cx: &mut Context<Self>) {
    if let Some(id) = self.preview
      && let Some(index) = self.state.lines.iter().position(|line| line.id == id)
    {
      self
        .scroller
        .update(cx, |scroller, cx| scroller.scroll_to_item(index, cx));
      self.preview = None;
    }
  }

  fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.focus(window, cx);
    let Some(text) = self.draft.update(cx, |draft, _| draft.submit(self.state.busy)) else {
      return;
    };
    let admission = self.model.read(cx).controller().chat(text);
    let draft = self.draft.downgrade();
    cx.spawn(async move |_, cx| {
      let result = admission
        .await
        .unwrap_or_else(|_| Err("Could not send the message. Try again.".to_owned()));
      let _ = draft.update(cx, |draft, cx| {
        draft.finish(result);
        cx.notify();
      });
    })
    .detach();
    cx.notify();
  }

  fn receive(&mut self, next: ChatState, cx: &mut Context<Self>) {
    let old = &self.state.lines;
    let new = &next.lines;
    self.scroller.update(cx, |list, cx| {
      // The host only appends, evicts from the front, or revises an existing line in place. A watch update can
      // coalesce all three. Keep the reader's anchor rather than scrolling them back down on each streamed word.
      let Some(start) = new
        .first()
        .and_then(|first| old.iter().position(|line| line.id == first.id))
      else {
        list.reset(new.len(), cx);
        return;
      };
      if start != 0 {
        list.splice(0..start, 0, cx);
      }
      for (index, (old, new)) in old.iter().skip(start).zip(new).enumerate() {
        if !Arc::ptr_eq(old, new) {
          list.remeasure_items(index..index + 1, cx);
        }
      }
      if new.len() > list.item_count() {
        list.append(new.len() - list.item_count(), cx);
      }
    });
    self.state = next;
    // The session event and the shared transcript arrive on different channels.
    self.reveal_update(cx);
    cx.notify();
  }

  fn history(&self, cx: &Context<Self>) -> Div {
    let body = div().flex_1().min_h_0();
    if self.state.lines.is_empty() {
      return body.flex().items_center().justify_center().child(
        v_flex()
          .items_center()
          .gap_4()
          .child(
            h_flex()
              .size(px(56.0))
              .justify_center()
              .rounded(px(13.0))
              .bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(0x3a_9a_6c), 0.0),
                linear_color_stop(rgb(0x1d_5a_40), 1.0),
              ))
              .child(waveform(32.0, rgb(0xf3_f1_e9).into())),
          )
          .child(
            div()
              .text_size(px(20.0))
              .font_weight(FontWeight::MEDIUM)
              .child(Text::new("chat-invitation".into(), "Ask about your agents".into())),
          ),
      );
    }
    let view = cx.entity();
    body.child(
      MessageScroller::new("chat-history", self.scroller.clone(), move |index, _, cx| {
        div().children(view.read(cx).state.lines.get(index).map(|line| message(line, cx)))
      })
      .with_row_style(StyleRefinement::default().px_5().pt_5().pb_0())
      .with_jump_button_renderer(|button| button.accessibility_label("Jump to latest")),
    )
  }

  fn composer(&self, cx: &Context<Self>) -> Div {
    let draft = self.draft.read(cx);
    let status = draft.status(&self.state, self.tool.as_deref()).or_else(|| {
      let id = self.preview?;
      let state = self.model.read(cx).state().read(cx);
      Some((state.notification(id)?.body.clone().into(), Tone::Muted))
    });
    let input = Textarea::new(&self.input)
      .aria_label("Message Noberro")
      .text_size(px(15.0))
      .min_h_0()
      .h(px(36.0));
    let send = Button::new("chat-send")
      .icon(IconName::ArrowUp)
      .primary()
      .rounded(px(16.0))
      .accessibility_label("Send message")
      .tooltip("Send message")
      .disabled(!draft.can_send(self.state.busy))
      .on_click(cx.listener(|view, _, window, cx| view.send(window, cx)));
    v_flex()
      .flex_none()
      .px_4()
      .pb_4()
      .child(div().h_6().px_2().children(status.map(|(text, tone)| {
        div()
          .id("chat-status")
          .role(if tone == Tone::Bad {
            gpui_kit::Role::Alert
          } else {
            gpui_kit::Role::Status
          })
          .aria_label(text.clone())
          .child(ui::status(text.clone(), tone, cx))
          .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
      })))
      .child(
        InputGroup::new("chat-composer")
          .focus_ring(false)
          .rounded(px(25.0))
          .bg(cx.theme().foreground.opacity(0.04))
          .border_color(cx.theme().border)
          .px_0p5()
          .input(input)
          .addon(InputGroupAddon::new("more").py_2().child(chat_menu(self.model.clone())))
          .addon(
            InputGroupAddon::new("send")
              .align(InputGroupAddonAlignment::InlineEnd)
              .py_2()
              .child(send),
          ),
      )
  }
}

impl Render for ChatView {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    v_flex()
      .size_full()
      .min_h_0()
      .min_w_0()
      .text_color(cx.theme().foreground)
      .child(self.history(cx))
      .child(self.composer(cx))
  }
}

fn chat_menu(model: Entity<AppModel>) -> impl IntoElement {
  Button::new("chat-more")
    .ghost()
    .rounded(px(16.0))
    .icon(IconName::Ellipsis)
    .accessibility_label("Chat options")
    .tooltip("Chat options")
    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
      let context = model.clone();
      let reset = model.clone();
      let minimize = model.clone();
      let settings = model.clone();
      menu
        .accessibility_label("Chat options")
        .item(PopupMenuItem::new("Show context").on_click(move |_, _, cx| crate::context::open(context.clone(), cx)))
        .item(
          PopupMenuItem::new("New conversation")
            .icon(IconName::Plus)
            .on_click(move |_, _, cx| reset.update(cx, |model, cx| model.confirm_reset(cx))),
        )
        .item(
          PopupMenuItem::new("Minimize to orb")
            .icon(IconName::Minimize2)
            .on_click(move |_, _, cx| minimize.update(cx, |model, cx| model.minimize_chat(cx))),
        )
        .item(
          PopupMenuItem::new("Settings")
            .icon(IconName::Settings)
            .on_click(move |_, _, cx| {
              settings.update(cx, |model, cx| model.collapse_chat(cx));
              let target = settings::last_target(settings.read(cx).config(), cx);
              crate::app::preferences::open_settings(settings.clone(), target, cx);
            }),
        )
    })
}

/// Scale the five bars of the app icon by the height of the middle bar.
pub fn waveform(height: f32, color: Hsla) -> Div {
  let scale = height / 470.0;
  h_flex().gap(px(54.0 * scale)).children(
    [190.0, 330.0, 470.0, 330.0, 190.0]
      .into_iter()
      .map(|bar| div().w(px(64.0 * scale)).h(px(bar * scale)).rounded_full().bg(color)),
  )
}

fn web_url(destination: &str) -> Option<String> {
  let url = Url::parse(destination).ok()?;
  (matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none())
    .then(|| url.into())
}

fn reply(line: &TranscriptLine) -> TextView {
  let style = TextViewStyle::default()
    .paragraph_gap(rems(0.5))
    .heading_font_size(|level, _| match level {
      1 => px(19.0),
      2 => px(17.0),
      _ => px(15.0),
    });
  TextView::markdown(("reply", line.id), line.text.clone())
    .style(style)
    .w_full()
    .min_w_0()
    // Replies are untrusted. Show image alt text without fetching or decoding the supplied source.
    .markdown_extensions(MarkdownExtensions::default().raw_html(false))
    .image_source(|_| {
      ImageSource::Custom(Arc::new(|_, _| {
        Some(Err(ImageCacheError::Asset("Images blocked".into())))
      }))
    })
    .link(|link, _| web_url(&link.url).map(|url| link.clone().url(url)))
}

fn message(line: &TranscriptLine, cx: &App) -> impl IntoElement {
  let content = BubbleContent::new().text_size(px(15.0)).line_height(px(22.0));
  let (name, side, bubble) = match line.role {
    Role::User => (
      "You",
      MessageAlignment::End,
      Bubble::new().with_variant(BubbleVariant::Tinted).content(
        content
          .border_0()
          .rounded(px(18.0))
          .px(px(14.0))
          .py(px(9.0))
          .bg(accent(cx).opacity(if cx.theme().is_dark() { 0.18 } else { 0.10 }))
          .child(Text::new("body".into(), line.text.clone().into())),
      ),
    ),
    Role::Assistant => (
      "Noberro",
      MessageAlignment::Start,
      Bubble::new()
        .with_variant(BubbleVariant::Ghost)
        .content(content.child(reply(line))),
    ),
  };
  div()
    .id(("message", line.id))
    .role(gpui_kit::Role::ListItem)
    .aria_label(name)
    .child(
      Message::new()
        .alignment(side)
        .content(MessageContent::new().bubble(bubble)),
    )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn replies_only_open_web_links_without_credentials() {
    assert_eq!(
      web_url("HTTPS://EXAMPLE.COM/docs?q=chat#reply").as_deref(),
      Some("https://example.com/docs?q=chat#reply")
    );
    for destination in [
      "file:///tmp/project",
      "javascript:alert(1)",
      "data:text/html,test",
      "studio://open",
      "//example.com",
      "https://example.com@studio.local",
    ] {
      assert!(web_url(destination).is_none());
    }
  }

  #[test]
  fn rejection_keeps_the_message_and_retry_clears_it_only_after_admission() {
    let mut draft = Draft::default();
    draft.edit(&Rope::from_str("Check the billing agent"));
    assert!(draft.submit(true).is_none());
    assert_eq!(draft.submit(false).as_deref(), Some("Check the billing agent"));
    assert!(draft.submit(false).is_none());
    draft.finish(Err("Wait for a pause".to_owned()));
    assert_eq!(draft.error.as_deref(), Some("Wait for a pause"));
    assert_eq!(draft.submit(false).as_deref(), Some("Check the billing agent"));
    draft.finish(Ok(()));
    assert_eq!(draft.text.len(), 0);
    assert!(draft.error.is_none());
  }

  #[test]
  fn admission_does_not_clear_an_edit_made_while_sending() {
    let mut draft = Draft::default();
    draft.edit(&Rope::from_str("Go ahead"));
    assert!(draft.submit(false).is_some());
    draft.edit(&Rope::from_str("What about the other agent?"));
    draft.finish(Ok(()));
    assert_eq!(draft.submit(false).as_deref(), Some("What about the other agent?"));
  }

  #[test]
  fn the_composer_limits_bytes_not_characters_and_never_sends_blank_lines() {
    let mut draft = Draft::default();
    draft.edit(&Rope::from_str(" \n\t"));
    assert!(draft.submit(false).is_none());
    let full = "é".repeat(CHAT_TEXT_BYTES / 2);
    draft.edit(&Rope::from(format!("{full}a")));
    assert!(draft.submit(false).is_none());
    draft.edit(&Rope::from_str(&full));
    assert_eq!(draft.submit(false), Some(full));
  }
}
