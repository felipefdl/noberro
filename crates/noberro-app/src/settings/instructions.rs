//! The role and personal preferences belong to one assistant. A generated role is read-only until Use.

mod references;
pub(super) use references::References;

use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::{
  AppContext as _, Context, Div, Entity, ParentElement as _, Styled as _, Task, Window, div, px, relative,
};
use noberro_session::prompts::is_instruction_template;
use noberro_session::{ProfileConfig, profile::ReferenceTool};

use super::fields::Field;
use super::ui::{self, Tone};
use super::{SettingsTarget, SettingsView};
use crate::app::preferences::RoleProposal;
use crate::platform;

// Dropping a Tokio handle detaches its task. Stop must also prevent any later reference calls.
struct CancelRequest(tokio::task::AbortHandle);

impl Drop for CancelRequest {
  fn drop(&mut self) {
    self.0.abort();
  }
}

struct Review {
  proposal: RoleProposal,
  editor: Entity<EditorState>,
  proposed: bool,
}

#[derive(Default)]
pub(super) struct InstructionsPane {
  prompt: Option<Field>,
  brief: Option<Entity<InputState>>,
  generating: Option<Task<()>>,
  review: Option<Review>,
  error: Option<String>,
}

impl InstructionsPane {
  pub(super) fn invalidate(&mut self) {
    if self.generating.take().is_some() || self.review.take().is_some() {
      self.error = Some("The role or tools changed. Generate a new role.".into());
    }
  }

  pub(super) const fn reviewing(&self) -> bool {
    self.review.is_some()
  }

  pub(super) const fn pending(&self) -> bool {
    self.review.is_some() || self.generating.is_some()
  }
}

fn same_revision(proposal: &RoleProposal, target: &SettingsTarget, revision: Option<u64>) -> bool {
  matches!(target, SettingsTarget::Profile { id, tab: super::ProfileTab::Instructions } if *id == proposal.profile)
    && revision == Some(proposal.revision)
}

fn current(proposal: &RoleProposal, target: &SettingsTarget, revision: Option<u64>, picks: &[ReferenceTool]) -> bool {
  same_revision(proposal, target, revision) && proposal.picks == picks
}

fn role_mismatch(profile: &ProfileConfig) -> bool {
  let Some(labels) = &profile.role_connectors else {
    return false;
  };
  let mut assigned = profile.connectors.iter().filter(|server| server.enabled);
  assigned.clone().count() != labels.len() || assigned.any(|server| !labels.contains(&server.label))
}

impl SettingsView {
  pub(super) fn start_instructions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.instructions.brief =
      Some(cx.new(|cx| InputState::new(window, cx).placeholder("What should this assistant do?")));
  }

  pub(super) fn sync_instructions(&mut self, cx: &Context<Self>) {
    if let Some(review) = &self.instructions.review
      && !current(
        &review.proposal,
        &self.target,
        self.model.read(cx).role_revision(&review.proposal.profile),
        self.references.picks(&review.proposal.profile),
      )
    {
      self.instructions.invalidate();
    }
  }

  fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.instructions.pending() || !self.commit_field(Field::Role, Some(window), cx) {
      return;
    }
    let (SettingsTarget::Profile { id, .. }, Some(brief)) = (&self.target, &self.instructions.brief) else {
      return;
    };
    let description = brief.read(cx).value();
    if description.trim().is_empty() {
      brief.update(cx, |input, cx| input.focus(window, cx));
      self.instructions.error = Some("Describe what this assistant should do first.".into());
      cx.notify();
      return;
    }
    self.model.update(cx, crate::app::AppModel::follow_file);
    let picks = self.references.picks(id).to_vec();
    let request = match self
      .model
      .read(cx)
      .request_role(id, description.to_string(), picks.clone())
    {
      Ok(request) => request,
      Err(error) => {
        self.instructions.error = Some(error);
        cx.notify();
        return;
      }
    };
    self.instructions.error = None;
    let cancel = CancelRequest(request.abort_handle());
    self.instructions.generating = Some(cx.spawn_in(window, async move |this, cx| {
      let _cancel = cancel;
      let result = request
        .await
        .map_err(|_| "Role generation stopped. Try again.".to_owned())
        .flatten();
      let _ = this.update_in(cx, |view, window, cx| {
        view.instructions.generating = None;
        view.model.update(cx, crate::app::AppModel::follow_file);
        match result {
          Ok(proposal)
            if view.references.picks(&proposal.profile) == picks
              && same_revision(
                &proposal,
                &view.target,
                view.model.read(cx).role_revision(&proposal.profile),
              ) =>
          {
            view.references.set(&proposal.profile, proposal.picks.clone());
            let editor = cx.new(|cx| {
              EditorState::new(window, cx)
                .language("markdown")
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .default_value(proposal.text.clone())
            });
            view.instructions.review = Some(Review {
              proposal,
              editor,
              proposed: true,
            });
          }
          Ok(_) => view.instructions.error = Some("The role or tools changed. Generate a new role.".into()),
          Err(error) => view.instructions.error = Some(error),
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn review_role(&mut self, use_text: bool, window: &mut Window, cx: &mut Context<Self>) {
    let Some(review) = &self.instructions.review else {
      return;
    };
    self.error = None;
    if use_text
      && !current(
        &review.proposal,
        &self.target,
        self.model.read(cx).role_revision(&review.proposal.profile),
        self.references.picks(&review.proposal.profile),
      )
    {
      self.instructions.error = Some("The role or tools changed. Generate a new role.".into());
    } else if use_text && let Err(error) = self.model.update(cx, |model, cx| model.use_role(&review.proposal, cx)) {
      self.instructions.error = Some(error);
    } else {
      self.instructions.review = None;
      self.instructions.error = None;
      self.sync_fields(window, cx);
    }
    cx.notify();
  }

  fn reset_prompt(&self, field: Field, window: &Window, cx: &Context<Self>) {
    let SettingsTarget::Profile { id, .. } = &self.target else {
      return;
    };
    let id = id.clone();
    let Some(original) = self.model.read(cx).config().profile(&id).cloned() else {
      return;
    };
    let question = match field {
      Field::Role => "Reset this role to its template?",
      Field::Preferences => "Clear these preferences?",
      _ => return,
    };
    cx.spawn_in(window, async move |this, cx| {
      if !platform::confirm(
        question,
        "This replaces the current text. You cannot undo it.",
        "Replace",
        "Cancel",
      ) {
        return;
      }
      let _ = this.update_in(cx, |view, window, cx| {
        if !matches!(&view.target, SettingsTarget::Profile { id: selected, .. } if *selected == id) {
          return;
        }
        let result = view.model.update(cx, |model, cx| {
          model.edit(
            |config| {
              let profile = config.profile_mut(&id)?;
              if *profile != original {
                return Err(noberro_session::EditError::Invalid(
                  "The profile changed. Review its text before resetting.".into(),
                ));
              }
              match field {
                Field::Role => {
                  profile.role = None;
                  profile.role_connectors = None;
                }
                Field::Preferences => profile.instructions = None,
                _ => return Ok(()),
              }
              Ok(())
            },
            cx,
          )
        });
        view.instructions.error = result.err();
        if view.instructions.error.is_none() {
          view.load_fields(window, cx);
        }
        cx.notify();
      });
    })
    .detach();
  }

  pub(super) fn instructions_page(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let field = self.instructions.prompt.unwrap_or(Field::Role);
    let line = Self::instruction_segments(field, cx);
    self.prompt_editor(profile, field, line, cx)
  }

  fn instruction_segments(field: Field, cx: &Context<Self>) -> Div {
    let this = cx.weak_entity();
    let segments = ui::segmented(
      "prompt",
      &[("Role", Field::Role), ("Preferences", Field::Preferences)],
      field,
      move |next, cx| {
        let _ = this.update(cx, |view, cx| {
          if next != field && view.commit_field(field, None, cx) {
            view.instructions.prompt = Some(next);
            cx.notify();
          }
        });
      },
      cx,
    );
    h_flex()
      .justify_between()
      .items_center()
      .h(px(34.0))
      .flex_none()
      .child(segments)
  }

  fn prompt_editor(&self, profile: &ProfileConfig, field: Field, line: Div, cx: &Context<Self>) -> Vec<Div> {
    let reset = if field == Field::Role {
      "Reset role to template"
    } else {
      "Clear preferences"
    };
    let line = line.child(
      ui::button("reset-prompt", reset)
        .disabled(self.instructions.pending())
        .on_click(cx.listener(move |view, _, window, cx| {
          if view.commit_fields(Some(window), cx) {
            view.reset_prompt(field, window, cx);
          }
        })),
    );
    let review = self.instructions.review.as_ref().filter(|_| field == Field::Role);
    let tools = self.prompt_tools(field, review, cx);
    let status = match (self.instructions.error.as_ref(), review) {
      (Some(error), _) => ui::status(error.clone(), Tone::Bad, cx),
      (None, Some(review)) if !review.proposal.warnings.is_empty() => {
        ui::status(review.proposal.warnings.join(" "), Tone::Warning, cx)
      }
      (None, _) if self.instructions.generating.is_some() => {
        ui::status("Checking tools and writing the role...", Tone::Muted, cx)
      }
      (None, _) if field == Field::Role && role_mismatch(profile) => {
        ui::status("This role was written for different connectors.", Tone::Warning, cx)
      }
      (None, _)
        if field == Field::Preferences && profile.instructions.as_deref().is_some_and(is_instruction_template) =>
      {
        ui::status(
          "The built-in instructions are ignored here. Keep only your preferences.",
          Tone::Warning,
          cx,
        )
      }
      (None, _) => ui::status("", Tone::Muted, cx),
    };
    let text = review.filter(|review| review.proposed).map_or_else(
      || self.text_area(field, cx),
      |review| {
        v_flex()
          .flex_1()
          .min_h_0()
          .child(
            Editor::new(&review.editor)
              .aria_label("Proposed role")
              .readonly(true)
              .h(relative(1.0)),
          )
          .child(ui::status("", Tone::Muted, cx))
      },
    );
    vec![
      v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(line)
        .child(tools)
        .child(status)
        .child(text),
    ]
  }

  fn prompt_tools(&self, field: Field, review: Option<&Review>, cx: &Context<Self>) -> Div {
    let mut tools = h_flex().flex_none().h(px(34.0)).gap_2().items_center();
    if let Some(review) = review {
      let this = cx.weak_entity();
      tools = tools
        .child(ui::segmented(
          "compare-role",
          &[("Original", false), ("Proposed", true)],
          review.proposed,
          move |proposed, cx| {
            let _ = this.update(cx, |view, cx| {
              if let Some(review) = &mut view.instructions.review {
                review.proposed = proposed;
                cx.notify();
              }
            });
          },
          cx,
        ))
        .child(div().flex_1())
        .child(
          ui::button("discard-role", "Discard")
            .on_click(cx.listener(|view, _, window, cx| view.review_role(false, window, cx))),
        )
        .child(
          ui::button("use-role", "Use").on_click(cx.listener(|view, _, window, cx| view.review_role(true, window, cx))),
        );
    } else if field == Field::Role
      && let Some(brief) = &self.instructions.brief
    {
      let running = self.instructions.generating.is_some();
      let action = ui::button("generate-role", if running { "Stop" } else { "Generate" }).on_click(cx.listener(
        move |view, _, window, cx| {
          if running {
            view.instructions.generating = None;
            view.error = None;
            cx.notify();
          } else {
            view.generate(window, cx);
          }
        },
      ));
      let count = self.reference_count();
      let count = if count == 0 {
        "None".to_owned()
      } else {
        count.to_string()
      };
      tools = tools
        .child(
          div()
            .flex_1()
            .min_w_0()
            .child(Input::new(brief).aria_label("Describe the role").disabled(running)),
        )
        .child(
          ui::button("reference-tools", format!("Reference tools: {count}"))
            .w(px(178.0))
            .disabled(running)
            .on_click(cx.listener(|view, _, window, cx| view.show_references(window, cx))),
        )
        .child(h_flex().justify_end().w(px(100.0)).child(action));
    } else {
      tools = tools.child(ui::help(
        "Add preferences for this assistant. Use # for a topic and - for a rule.",
        cx,
      ));
    }
    tools
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::app::preferences::ProfileTab;
  use noberro_session::{Config, Preset};

  #[test]
  fn generated_text_is_discarded_after_a_tool_edit_profile_switch_or_removal() {
    let mut config = Config::default();
    let profile = config.active().unwrap().id.clone();
    let second = config.add_profile(Preset::General).unwrap();
    let target = SettingsTarget::Profile {
      id: profile.clone(),
      tab: ProfileTab::Instructions,
    };
    let proposal = RoleProposal {
      profile,
      revision: 7,
      text: "Plan the next session.".into(),
      connectors: vec!["studio".into()],
      picks: Vec::new(),
      warnings: Vec::new(),
    };
    assert!(current(&proposal, &target, Some(7), &[]));
    assert!(!current(
      &proposal,
      &target,
      Some(7),
      &[ReferenceTool {
        connector: "studio".into(),
        name: "lights".into()
      }]
    ));
    assert!(!current(&proposal, &target, Some(8), &[]));
    assert!(!current(&proposal, &target, None, &[]));
    let switched = SettingsTarget::Profile {
      id: second,
      tab: ProfileTab::Instructions,
    };
    assert!(!current(&proposal, &switched, Some(7), &[]));
  }
}
