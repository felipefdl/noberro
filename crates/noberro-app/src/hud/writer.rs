//! A writer takes over the full panel without changing the main conversation or its chat draft.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Escape, InputEvent, Undo};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
  App, AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _, KeyDownEvent, ParentElement as _,
  StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use noberro_session::audio::Levels;
use noberro_session::{Author, ShortcutTarget, WriterMode, WriterPhase, WriterState};

use super::wave::Voice;
use super::{BUTTON_SIZE, COMPACT, Hud, HudView, Palette, ROW_MARGIN, error_caption, panel_button, wave_row};
use crate::controller::{Control, Controller, WriterEvent};

#[derive(Default)]
struct ClipboardStrip {
  text: gpui_kit::SharedString,
  preview: gpui_kit::SharedString,
  shortened: bool,
}

impl ClipboardStrip {
  fn new(snapshot: &noberro_session::WriterClipboard) -> Self {
    Self {
      text: snapshot.text().to_owned().into(),
      preview: snapshot.text().replace(['\r', '\n', '\t'], " ").into(),
      shortened: snapshot.shortened(),
    }
  }
}

pub(super) struct Writing {
  id: u64,
  name: gpui_kit::SharedString,
  mode: WriterMode,
  controller: Controller,
  state: WriterState,
  restarting: Option<u64>,
  clipboard: Option<ClipboardStrip>,
  levels: Levels,
  shortcut: String,
  hint: gpui_kit::SharedString,
  local_revision: u64,
  from_orb: bool,
}

impl Writing {
  fn remove_clipboard(&mut self, cx: &mut Context<Self>) {
    if self.restarting.is_none() && self.id != 0 {
      self.clipboard = Some(ClipboardStrip::default());
      self.restarting = Some(self.state.take);
      self.control(Control::RemoveClipboard(self.state.take));
      cx.notify();
    }
  }

  fn control(&self, action: Control) {
    self.controller.control_writer(self.id, action);
  }

  fn start_over(&mut self, cx: &mut Context<Self>) {
    if self.restarting.is_none() && self.id != 0 {
      self.restarting = Some(self.state.take);
      self.control(Control::StartOver(self.state.take));
      cx.notify();
    }
  }

  pub(super) fn close(&self) {
    self.control(Control::Close);
  }

  fn refresh_keys(&mut self, model: &super::AppModel) {
    let target = ShortcutTarget::Writer {
      id: self.state.writer.clone(),
      mode: self.mode,
    };
    let keys = model
      .config()
      .writer(&self.state.writer)
      .filter(|_| model.hotkey_error(&target).is_none())
      .map_or("", |item| item.hotkey(self.mode));
    keys.clone_into(&mut self.shortcut);
    self.refresh_hint();
  }

  fn refresh_hint(&mut self) {
    self.hint = hint(&self.state, &self.shortcut).into();
  }

  fn owns_undo(&self) -> bool {
    self.local_revision <= self.state.draft.revision && agent_undo(&self.state)
  }

  fn update(&mut self, mut next: WriterState, cx: &mut Context<Self>) {
    if let Some(discarded) = self.restarting {
      if next.take <= discarded {
        return;
      }
      if next.phase != WriterPhase::Connecting {
        self.restarting = None;
      }
    }
    if let WriterPhase::Error(message) = &mut next.phase {
      writer_error(message);
    }
    if let Some(text) = clipboard_text(self.id, &self.state, &next) {
      cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    }
    let hint_changed = self.mode != next.mode
      || self.state.phase != next.phase
      || self.state.can_retry != next.can_retry
      || (self.state.draft.revision != next.draft.revision
        && matches!(next.phase, WriterPhase::Written | WriterPhase::Error(_)));
    self.mode = next.mode;
    self.state = next;
    if hint_changed {
      self.refresh_hint();
    }
    cx.notify();
  }
}

fn writer_error(message: &mut String) {
  if let Some((id, _)) = message
    .strip_prefix("Add your ")
    .and_then(|text| text.split_once(" API key with `noberro key set "))
    && let Some(info) = noberro_session::provider::info(id)
  {
    *message = format!("Add your {} API key in Settings to start writing.", info.name);
  }
}

fn agent_undo(state: &WriterState) -> bool {
  state.draft.author == Author::Agent && state.can_undo
}

fn clipboard_text<'a>(run: u64, previous: &WriterState, next: &'a WriterState) -> Option<&'a str> {
  // Run zero is a demo. Written and Done are separate copy requests even for the same revision.
  (run != 0
    && next.copy
    && !next.draft.text.is_empty()
    && matches!(next.phase, WriterPhase::Written | WriterPhase::Done)
    && (!previous.copy
      || previous.phase != next.phase
      || previous.generation != next.generation
      || previous.draft.revision != next.draft.revision))
    .then_some(next.draft.text.as_str())
}

impl Hud {
  /// Snapshots can arrive before the window has opened. Keep them outside the window until it is ready.
  pub fn writing(&mut self, event: WriterEvent, cx: &mut Context<Self>) {
    match event {
      WriterEvent::Opened(id, definition, name, mode, clipboard) => {
        let Some(model) = self.model.upgrade() else { return };
        let controller = model.read(cx).controller().clone();
        self.writer = Some(cx.new(|cx: &mut Context<Writing>| {
          let mut writer = Writing {
            id,
            name: name.into(),
            mode,
            controller,
            restarting: None,
            clipboard: clipboard.as_ref().map(ClipboardStrip::new),
            state: WriterState {
              writer: definition,
              mode,
              ..WriterState::default()
            },
            levels: Levels::default(),
            shortcut: String::new(),
            hint: gpui_kit::SharedString::default(),
            local_revision: 0,
            from_orb: self.minimized,
          };
          writer.refresh_keys(model.read(cx));
          cx.observe(&model, |writer, model, cx| {
            writer.refresh_keys(model.read(cx));
            cx.notify();
          })
          .detach();
          writer
        }));
        self.set_chat(self.chat.clone(), cx);
      }
      WriterEvent::State(id, state) => {
        if let Some(writer) = self.writer.as_ref().filter(|writer| writer.read(cx).id == id) {
          let model = self.model.upgrade();
          writer.update(cx, |writer, cx| {
            if state.generation < writer.state.generation {
              return;
            }
            let switched = writer.mode != state.mode;
            writer.update(state, cx);
            if switched && let Some(model) = model {
              writer.refresh_keys(model.read(cx));
            }
          });
        }
      }
      WriterEvent::Levels(id, levels) => {
        if let Some(writer) = self.writer.as_ref().filter(|writer| writer.read(cx).id == id) {
          writer.update(cx, |writer, cx| {
            writer.levels = levels;
            cx.notify();
          });
        }
      }
      WriterEvent::Closed(id) => {
        if let Some(writer) = self.writer.as_ref().filter(|writer| writer.read(cx).id == id) {
          let from_orb = writer.read(cx).from_orb;
          self.writer = None;
          if from_orb {
            self.set_minimized(true, cx);
          } else {
            self.set_chat(self.chat.clone(), cx);
          }
        }
      }
    }
  }
}

pub(super) fn key(writing: &Entity<Writing>, event: &KeyDownEvent, cx: &mut App) {
  let key = &event.keystroke;
  let writer = writing.read(cx);
  if key.key == "escape" || (key.key == "w" && key.modifiers.platform) {
    writer.close();
  } else if key.key == "r"
    && key.modifiers.platform
    && !key.modifiers.shift
    && !key.modifiers.alt
    && !key.modifiers.control
  {
    if !event.is_held {
      writing.update(cx, Writing::start_over);
    }
  } else if key.key == "z" && key.modifiers.platform && !key.modifiers.shift && writer.owns_undo() {
    writer.control(Control::Undo);
  } else {
    return;
  }
  cx.stop_propagation();
}

pub(super) struct WriterPane {
  pub(super) writing: Entity<Writing>,
  pub(super) levels: Levels,
  voice: Voice,
  revision: u64,
  input: Entity<EditorState>,
  _subscriptions: [Subscription; 2],
}

impl WriterPane {
  pub(super) const fn voice(&self) -> Voice {
    self.voice
  }

  fn receive(&mut self, window: &mut Window, cx: &mut Context<HudView>) {
    let writer = self.writing.read(cx);
    self.levels = writer.levels;
    let state = &writer.state;
    self.voice = presentation(&state.phase).0;
    if state.draft.revision <= self.revision {
      return;
    }
    self.revision = state.draft.revision;
    // Local keystrokes already changed the field. Undo also has author Person, but returns different text.
    if state.draft.author == Author::Person && self.input.read(cx).value().as_ref() == state.draft.text {
      return;
    }
    let text = state.draft.text.clone();
    self.input.update(cx, |input, cx| {
      let offset = input.scroll_offset();
      let selections = input.selections();
      input.set_value(text, window, cx);
      input.set_selections(selections, cx);
      input.set_scroll_offset(offset, cx);
    });
  }
}

const fn presentation(phase: &WriterPhase) -> (Voice, &'static str) {
  match phase {
    WriterPhase::Connecting => (Voice::Waiting, "Connecting"),
    WriterPhase::Listening => (Voice::Person, "Listening"),
    WriterPhase::Thinking => (Voice::Thinking, "Thinking"),
    WriterPhase::Speaking => (Voice::Assistant, "Speaking"),
    WriterPhase::Recording => (Voice::Person, "Recording"),
    WriterPhase::Transcribing => (Voice::Thinking, "Transcribing"),
    WriterPhase::Writing => (Voice::Thinking, "Writing"),
    WriterPhase::Written => (Voice::Still, "Written"),
    WriterPhase::Done => (Voice::Still, "Done"),
    WriterPhase::Error(_) => (Voice::Still, "Error"),
  }
}

/// The button label and the same action as a verb in the shortcut hint.
fn primary_action(state: &WriterState) -> Option<(&'static str, &'static str)> {
  match (state.mode, &state.phase) {
    (_, WriterPhase::Error(_)) if matches!(Control::primary(state), Control::Retry) => Some(("Try again", "try again")),
    (WriterMode::OneShot, WriterPhase::Error(_)) if state.can_retry => Some(("Copy and close", "copy and close")),
    (WriterMode::Discuss, WriterPhase::Error(_)) if state.draft.text.is_empty() => None,
    (WriterMode::Discuss, _) => Some(("End and copy", "end and copy")),
    (_, WriterPhase::Recording) => Some(("Finish", "finish")),
    (_, WriterPhase::Written) => Some(("Copy and close", "copy and close")),
    _ => None,
  }
}

fn hint(state: &WriterState, shortcut: &str) -> String {
  let keys = shortcut.trim();
  let close = matches!(
    state.phase,
    WriterPhase::Written | WriterPhase::Error(_) | WriterPhase::Done
  );
  let escape = if close { "Esc to close" } else { "Esc to cancel" };
  let copied = if state.phase == WriterPhase::Written && state.copy {
    "Copied · "
  } else {
    ""
  };
  match primary_action(state) {
    Some((label, _)) if keys.is_empty() => format!("{copied}{label} · {escape}"),
    Some((_, verb)) => format!("{copied}{keys} to {verb} · {escape}"),
    None => escape.into(),
  }
}

impl HudView {
  pub(super) fn set_writer(&mut self, writing: &Entity<Writing>, window: &mut Window, cx: &mut Context<Self>) {
    self.activate(window, cx);
    if let Some(pane) = &self.writer
      && pane.writing == *writing
    {
      pane.input.update(cx, |input, cx| input.focus(window, cx));
      return;
    }
    crate::window::sync_appearance(window, cx);
    self.height.value = self.chat_height;
    let input = cx.new(|cx| {
      let input = EditorState::new(window, cx)
        .language("markdown")
        .line_number(false)
        .folding(false)
        .soft_wrap(true)
        .placeholder("Your draft will appear here.");
      input.focus(window, cx);
      input
    });
    let subscriptions = [
      cx.subscribe_in(&input, window, |view, input, event: &InputEvent, _, cx| {
        if matches!(event, InputEvent::Change)
          && let Some(pane) = &mut view.writer
        {
          let text = input.read(cx).value().to_string();
          pane.writing.update(cx, |writer, _| {
            writer.local_revision = pane.revision + 1;
            writer.control(Control::Edit(pane.revision, text));
          });
          // An older echo must not move the cursor back while more keystrokes are in flight.
          pane.revision += 1;
        }
      }),
      cx.observe_in(writing, window, |view, _, window, cx| {
        if let Some(pane) = &mut view.writer {
          pane.receive(window, cx);
          cx.notify();
        }
      }),
    ];
    let mut pane = WriterPane {
      writing: writing.clone(),
      levels: Levels::default(),
      voice: Voice::Waiting,
      revision: 0,
      input,
      _subscriptions: subscriptions,
    };
    pane.receive(window, cx);
    self.writer = Some(pane);
    cx.notify();
  }

  fn writer_header(&self, pane: &WriterPane, palette: &Palette, cx: &Context<Self>) -> Div {
    let writer = pane.writing.read(cx);
    let state = &writer.state;
    let (voice, label) = presentation(&state.phase);
    let color = match voice {
      Voice::Assistant => palette.speaking,
      Voice::Thinking => palette.thinking,
      Voice::Person => palette.text,
      _ if matches!(state.phase, WriterPhase::Error(_)) => palette.error,
      _ => palette.dim,
    };
    let bars = wave_row(
      voice,
      self.level(voice),
      self.started.elapsed().as_secs_f32(),
      self.access.reduce_motion,
      color,
      None,
    );
    let name = writer.name.clone();
    let title = v_flex()
      .flex_1()
      .min_w_0()
      .child(
        div()
          .id("writer-name")
          .text_sm()
          .font_semibold()
          .truncate()
          .child(name.clone())
          .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)),
      )
      .child(
        div()
          .text_xs()
          .text_color(color)
          .truncate()
          .child(if state.muted { "Muted" } else { label }),
      );
    let restart = Button::new("writer-start-over")
      .icon(IconName::RotateCcw)
      .ghost()
      .size(px(BUTTON_SIZE))
      .rounded(px(BUTTON_SIZE / 2.0))
      .accessibility_label("Start over")
      .tooltip("Start over")
      .disabled(writer.restarting.is_some())
      .on_click({
        let writing = pane.writing.clone();
        move |event, _, cx| {
          if event.click_count() == 1 {
            writing.update(cx, Writing::start_over);
          }
        }
      });
    let close = Button::new("writer-close")
      .icon(IconName::Close)
      .ghost()
      .size(px(BUTTON_SIZE))
      .rounded(px(BUTTON_SIZE / 2.0))
      .accessibility_label("Close writer")
      .tooltip("Close writer (Esc)")
      .on_click({
        let writing = pane.writing.clone();
        move |_, _, cx| writing.read(cx).close()
      });
    Self::draggable(h_flex(), cx)
      .h(px(COMPACT - 2.0))
      .flex_none()
      .pl(px(ROW_MARGIN))
      .pr(px(12.0))
      .gap(px(16.0))
      .child(bars)
      .child(title)
      .child(h_flex().flex_none().gap(px(4.0)).child(restart).child(close))
  }

  fn writer_caption(pane: &WriterPane, state: &WriterState) -> Div {
    if let WriterPhase::Error(message) = &state.phase {
      if state.can_retry && matches!(Control::primary(state), Control::Finish) {
        let writing = pane.writing.clone();
        h_flex()
          .w_full()
          .gap_2()
          .child(error_caption(message).flex_1().min_w_0())
          .child(
            Button::new("writer-retry")
              .label("Try again")
              .outline()
              .w(px(94.0))
              .on_click(move |_, _, cx| writing.read(cx).control(Control::Retry)),
          )
      } else {
        error_caption(message)
      }
    } else {
      div()
        .w_full()
        .h(px(60.0))
        .text_sm()
        .line_height(px(20.0))
        .line_clamp(3)
        .text_ellipsis()
        .child(if state.note.is_empty() {
          state.caption.clone()
        } else {
          state.note.clone()
        })
    }
  }

  fn writer_footer(pane: &WriterPane, palette: &Palette, cx: &Context<Self>) -> Div {
    // Reserve “Copy and close” on both sides so the mode switch never moves.
    const ACTION_WIDTH: f32 = 140.0;
    let writer = pane.writing.read(cx);
    let state = &writer.state;
    let writing = pane.writing.clone();
    let modes = crate::settings::ui::segmented(
      "writer-mode",
      &[("One shot", WriterMode::OneShot), ("Discuss", WriterMode::Discuss)],
      writer.mode,
      move |mode, cx| writing.read(cx).control(Control::Switch(mode)),
      cx,
    );
    let undo = Button::new("writer-undo")
      .label(if state.can_redo { "Redo" } else { "Undo" })
      .w(px(82.0))
      .outline()
      .disabled(!state.can_undo && !state.can_redo)
      .tooltip(if state.can_redo {
        "Redo the last writer change"
      } else if writer.owns_undo() {
        "Undo the last writer change (⌘Z)"
      } else {
        "Undo the last writer change"
      })
      .on_click({
        let writing = pane.writing.clone();
        move |_, _, cx| writing.read(cx).control(Control::Undo)
      });
    let finish = primary_action(state);
    let primary = finish.map(|(label, _)| {
      let writing = pane.writing.clone();
      panel_button("writer-finish", palette.speaking.opacity(0.12), palette.speaking, cx)
        .label(label)
        .w(px(ACTION_WIDTH))
        .on_click(move |_, _, cx| {
          let writer = writing.read(cx);
          writer.control(Control::primary(&writer.state));
        })
    });
    h_flex()
      .flex_none()
      .h(px(56.0))
      .w_full()
      .items_center()
      .child(h_flex().flex_none().w(px(ACTION_WIDTH)).child(undo))
      .child(h_flex().flex_1().justify_center().child(modes))
      .child(h_flex().flex_none().w(px(ACTION_WIDTH)).justify_end().children(primary))
  }

  fn clipboard_strip(pane: &WriterPane, snapshot: &ClipboardStrip, writer: &Writing) -> Div {
    let available = !snapshot.text.is_empty();
    let remove = available.then(|| {
      let writing = pane.writing.clone();
      Button::new("writer-remove-clipboard")
        .label("Remove")
        .outline()
        .disabled(writer.restarting.is_some())
        .on_click(move |_, _, cx| writing.update(cx, Writing::remove_clipboard))
    });
    let preview = available.then(|| {
      let text = snapshot.text.clone();
      div()
        .id("writer-clipboard-preview")
        .flex_1()
        .min_w_0()
        .truncate()
        .child(snapshot.preview.clone())
        .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
    });
    h_flex()
      .h(px(42.0))
      .w_full()
      .flex_none()
      .items_center()
      .gap_2()
      .text_xs()
      .child(div().flex_none().font_semibold().child(if !available {
        "No clipboard text"
      } else if snapshot.shortened {
        "Clipboard (shortened)"
      } else {
        "Clipboard"
      }))
      .child(h_flex().flex_1().min_w_0().children(preview))
      .child(h_flex().w(px(86.0)).flex_none().justify_end().children(remove))
  }

  pub(super) fn writer_content(&self, pane: &WriterPane, palette: &Palette, cx: &Context<Self>) -> Div {
    let header = self.writer_header(pane, palette, cx);
    let writer = pane.writing.read(cx);
    let state = &writer.state;
    let caption = Self::writer_caption(pane, state);
    let footer = Self::writer_footer(pane, palette, cx);
    v_flex().w_full().h(px(self.chat_height - 2.0)).child(header).child(
      v_flex()
        .px(px(ROW_MARGIN))
        .flex_1()
        .min_h_0()
        .child(div().h(px(68.0)).flex_none().child(caption))
        .children(
          writer
            .clipboard
            .as_ref()
            .map(|snapshot| Self::clipboard_strip(pane, snapshot, writer)),
        )
        .child(
          div()
            .flex_1()
            .min_h_0()
            .capture_action({
              let writing = pane.writing.clone();
              move |_: &Escape, _, cx| {
                writing.read(cx).close();
                cx.stop_propagation();
              }
            })
            .capture_action({
              let writing = pane.writing.clone();
              move |_: &Undo, _, cx| {
                let writer = writing.read(cx);
                if writer.owns_undo() {
                  writer.control(Control::Undo);
                  cx.stop_propagation();
                }
              }
            })
            .child(
              Editor::new(&pane.input)
                .aria_label("Draft")
                .readonly(
                  writer.mode == WriterMode::OneShot
                    && state.draft.text.is_empty()
                    && state.phase != WriterPhase::Written,
                )
                .h_full(),
            ),
        )
        .child(footer)
        .child(
          h_flex()
            .w_full()
            .flex_wrap()
            .overflow_hidden()
            .flex_none()
            .h(px(26.0))
            .text_xs()
            .items_start()
            .text_color(palette.dim)
            .child(div().h(px(26.0)).max_w_full().truncate().child(writer.hint.clone()))
            .child(div().h(px(26.0)).flex_none().child(" · ⌘R to start over")),
        ),
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use noberro_session::WriterDraft;

  #[test]
  fn writer_key_errors_name_the_provider_and_settings() {
    let mut error = "Add your xai API key with `noberro key set xai`.".to_owned();
    writer_error(&mut error);
    assert_eq!(error, "Add your xAI API key in Settings to start writing.");
  }

  #[test]
  fn writer_hints_follow_phase_and_available_keys() {
    for (mode, phase, keys, button) in [
      (
        WriterMode::Discuss,
        WriterPhase::Speaking,
        "Ctrl+J to end and copy · Esc to cancel",
        "End and copy · Esc to cancel",
      ),
      (
        WriterMode::OneShot,
        WriterPhase::Recording,
        "Ctrl+J to finish · Esc to cancel",
        "Finish · Esc to cancel",
      ),
      (
        WriterMode::OneShot,
        WriterPhase::Writing,
        "Esc to cancel",
        "Esc to cancel",
      ),
      (
        WriterMode::OneShot,
        WriterPhase::Written,
        "Copied · Ctrl+J to copy and close · Esc to close",
        "Copied · Copy and close · Esc to close",
      ),
    ] {
      let state = WriterState {
        mode,
        copy: phase == WriterPhase::Written,
        phase,
        draft: WriterDraft {
          text: "Ready".into(),
          ..Default::default()
        },
        ..WriterState::default()
      };
      assert_eq!(hint(&state, "Ctrl+J"), keys);
      assert_eq!(hint(&state, ""), button);
    }
  }

  #[test]
  fn only_explicit_copy_delivers_once_per_result() {
    let mut next = WriterState {
      phase: WriterPhase::Written,
      ..WriterState::default()
    };
    let before = WriterState {
      phase: WriterPhase::Writing,
      ..WriterState::default()
    };
    assert_eq!(clipboard_text(1, &before, &next), None);
    next.draft.text.push_str("Ready");
    assert_eq!(clipboard_text(1, &before, &next), None);
    next.copy = true;
    assert_eq!(clipboard_text(1, &before, &next), Some("Ready"));
    assert_eq!(clipboard_text(0, &before, &next), None);
    assert_eq!(clipboard_text(1, &next, &next), None);
    let mut done = next.clone();
    done.phase = WriterPhase::Done;
    assert_eq!(clipboard_text(1, &next, &done), Some("Ready"));
    assert_eq!(clipboard_text(0, &next, &done), None);
    assert_eq!(clipboard_text(1, &done, &done), None);
    done.draft.text.push('!');
    done.draft.revision += 1;
    assert_eq!(clipboard_text(1, &next, &done), Some("Ready!"));
    done.phase = WriterPhase::Error("Stopped".into());
    assert_eq!(clipboard_text(1, &before, &done), None);
  }

  #[test]
  fn writer_errors_offer_recovery_and_keep_discussion_edits() {
    let mut state = WriterState {
      mode: WriterMode::Discuss,
      phase: WriterPhase::Error("Disconnected".into()),
      ..WriterState::default()
    };
    assert_eq!(primary_action(&state), None);
    state.draft.text = "Studio".into();
    assert_eq!(primary_action(&state).unwrap().0, "End and copy");
    state.mode = WriterMode::OneShot;
    assert_eq!(primary_action(&state), None);
    state.can_retry = true;
    assert_eq!(primary_action(&state).unwrap().0, "Copy and close");
    assert!(matches!(Control::primary(&state), Control::Finish));
    state.draft.text.clear();
    assert_eq!(primary_action(&state).unwrap().0, "Try again");
    assert!(matches!(Control::primary(&state), Control::Retry));
    assert_eq!(hint(&state, "Ctrl+J"), "Ctrl+J to try again · Esc to close");
  }

  #[test]
  fn writer_edits_drop_the_copied_mark_and_leave_editor_undo_alone() {
    let mut state = WriterState {
      phase: WriterPhase::Written,
      copy: true,
      can_undo: true,
      draft: WriterDraft {
        text: "Ready".into(),
        author: Author::Agent,
        revision: 1,
      },
      ..WriterState::default()
    };
    assert!(agent_undo(&state));
    assert_eq!(primary_action(&state).unwrap().0, "Copy and close");
    assert!(hint(&state, "").starts_with("Copied"));
    state.copy = false;
    state.draft.author = Author::Person;
    state.draft.text.push('!');
    assert!(!agent_undo(&state));
    assert_eq!(primary_action(&state).unwrap().0, "Copy and close");
    assert_eq!(hint(&state, "Ctrl+J"), "Ctrl+J to copy and close · Esc to close");
  }
}
