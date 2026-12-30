//! Picks outlive the Instructions pane, but not the Settings window. Discovery never calls a tool.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::{Context, Div, ParentElement as _, Styled as _, Task, Window, div, px};
use noberro_session::config::McpRoute;
use noberro_session::profile::{ReferenceTool, RoleTools};
use noberro_session::{Config, ProfileId};

use super::{CancelRequest, SettingsTarget, SettingsView, Tone, ui};
use crate::settings::{editor_sheet, sheet_footer};

struct Choice {
  pick: ReferenceTool,
  description: String,
  read_only: Option<bool>,
}

struct Picker {
  revision: u64,
  loading: Option<Task<()>>,
  groups: BTreeMap<String, Vec<Choice>>,
  warnings: Vec<String>,
}

#[derive(Default)]
pub(in crate::settings) struct References {
  by_profile: HashMap<ProfileId, Vec<ReferenceTool>>,
  picker: Option<Picker>,
}

impl References {
  pub(super) fn picks(&self, id: &ProfileId) -> &[ReferenceTool] {
    self.by_profile.get(id).map_or(&[], Vec::as_slice)
  }

  pub(super) fn set(&mut self, id: &ProfileId, picks: Vec<ReferenceTool>) {
    self.by_profile.insert(id.clone(), picks);
  }

  pub(in crate::settings) fn dismiss(&mut self) -> bool {
    self.picker.take().is_some()
  }

  pub(in crate::settings) fn retain_profiles(&mut self, config: &Config) {
    self.by_profile.retain(|id, picks| {
      let Some(profile) = config.profile(id) else {
        return false;
      };
      picks.retain(|pick| {
        profile.connectors.iter().any(|server| {
          server.id == pick.connector
            && server.enabled
            && server.route == McpRoute::Local
            && server.offers_local_tool(&pick.name)
        })
      });
      !picks.is_empty()
    });
  }

  fn listed(&mut self, id: &ProfileId, listed: RoleTools) {
    let Some(picker) = self.picker.as_mut() else { return };
    picker.loading = None;
    picker.warnings = listed.warnings;
    if let Some(picks) = self.by_profile.get_mut(id) {
      picks.retain(|pick| listed.tools.iter().any(|tool| tool.reference.as_ref() == Some(pick)));
    }
    for tool in listed.tools {
      if let Some(pick) = tool.reference {
        picker.groups.entry(tool.source).or_default().push(Choice {
          pick,
          description: tool.description,
          read_only: tool.read_only,
        });
      }
    }
  }
}

impl SettingsView {
  pub(super) fn reference_count(&self) -> usize {
    match &self.target {
      SettingsTarget::Profile { id, .. } => self.references.picks(id).len(),
      _ => 0,
    }
  }

  pub(super) fn show_references(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.instructions.pending() || !self.commit_fields(Some(window), cx) {
      return;
    }
    self.model.update(cx, crate::app::AppModel::follow_file);
    let SettingsTarget::Profile { id, .. } = &self.target else {
      return;
    };
    let Some(revision) = self.model.read(cx).role_revision(id) else {
      return;
    };
    let request = self.model.read(cx).reference_tools(id);
    let cancel = CancelRequest(request.abort_handle());
    let owner = id.clone();
    let loading = cx.spawn_in(window, async move |this, cx| {
      let _cancel = cancel;
      let listed = request.await;
      let _ = this.update_in(cx, |view, _, cx| {
        if view.model.read(cx).role_revision(&owner) == Some(revision) {
          match listed {
            Ok(listed) => view.references.listed(&owner, listed),
            Err(_) => {
              if let Some(picker) = &mut view.references.picker {
                picker.loading = None;
                picker.warnings.push("Could not list reference tools.".into());
              }
            }
          }
          cx.notify();
        }
      });
    });
    self.references.picker = Some(Picker {
      revision,
      loading: Some(loading),
      groups: BTreeMap::new(),
      warnings: Vec::new(),
    });
    let this = cx.entity();
    window.open_sheet(cx, move |sheet, _, cx| {
      this.update(cx, |view, cx| {
        let done = Button::new("references-done")
          .primary()
          .label("Done")
          .on_click(cx.listener(|view, _, window, cx| {
            view.references.dismiss();
            window.close_sheet(cx);
            cx.notify();
          }));
        editor_sheet(sheet)
          .title("Reference tools")
          .child(view.reference_rows(cx))
          .footer(sheet_footer(h_flex().child(done), cx))
          .on_close(cx.listener(|view, _, _, cx| {
            view.references.dismiss();
            cx.notify();
          }))
      })
    });
  }

  fn reference_rows(&self, cx: &Context<Self>) -> Div {
    let body = v_flex().flex_none().gap(px(ui::SECTION_GAP)).child(div().text_sm().child(
      "Noberro calls the tools you pick, with no arguments, when you generate, and gives their output to the model that writes the role. Pick guide or skill tools."
    ));
    let (Some(picker), SettingsTarget::Profile { id, .. }) = (&self.references.picker, &self.target) else {
      return body;
    };
    if self.model.read(cx).role_revision(id) != Some(picker.revision) {
      return body.child(ui::status("Tools changed. Reopen Reference tools.", Tone::Warning, cx));
    }
    if picker.loading.is_some() {
      return body.child(ui::help("Checking tools...", cx));
    }
    let mut body = body.children(
      picker
        .warnings
        .iter()
        .map(|warning| ui::status(warning.clone(), Tone::Warning, cx)),
    );
    if picker.groups.is_empty() {
      return body.child(ui::help("No tools are available as references for this profile.", cx));
    }
    for (label, tools) in &picker.groups {
      let rows = tools
        .iter()
        .map(|tool| {
          let pick = tool.pick.clone();
          let owner = id.clone();
          let checkbox = Checkbox::new(format!("reference-{}-{}", pick.connector, pick.name))
            .accessibility_label(pick.name.clone())
            .checked(self.references.picks(id).contains(&pick))
            .on_change(cx.listener(move |view, checked, _, cx| {
              let picks = view.references.by_profile.entry(owner.clone()).or_default();
              if *checked {
                if !picks.contains(&pick) {
                  picks.push(pick.clone());
                }
              } else {
                picks.retain(|item| *item != pick);
              }
              cx.notify();
            }));
          let mut control = h_flex().items_center().gap_2();
          if let Some(read_only) = tool.read_only {
            control = control.child(
              div()
                .text_xs()
                .child(if read_only { "Read-only" } else { "May make changes" }),
            );
          }
          ui::row(
            tool.pick.name.clone(),
            Some(ui::help(tool.description.clone(), cx)),
            control.child(checkbox),
          )
        })
        .collect();
      body = body.child(ui::group(label.clone(), None, rows, cx));
    }
    body
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use noberro_session::profile::ToolSummary;

  #[test]
  fn picker_shows_only_eligible_tools_and_prunes_only_the_updated_profile() {
    let mut config = Config::default();
    let owner = config.active().unwrap().id.clone();
    let other = config.add_profile(noberro_session::Preset::General).unwrap();
    let pick = ReferenceTool {
      connector: "studio".into(),
      name: "lights".into(),
    };
    let mut references = References {
      picker: Some(Picker {
        revision: 0,
        loading: None,
        groups: BTreeMap::new(),
        warnings: vec![],
      }),
      ..References::default()
    };
    references.set(
      &owner,
      vec![
        pick.clone(),
        ReferenceTool {
          connector: "studio".into(),
          name: "gone".into(),
        },
      ],
    );
    references.set(&other, vec![pick.clone()]);
    let tool = ToolSummary {
      source: "Studio".into(),
      name: "studio__lights".into(),
      description: "Lights".into(),
      read_only: Some(true),
      destructive: None,
      no_arguments: true,
      reference: Some(pick.clone()),
    };
    let blocked = ToolSummary {
      name: "studio__remove".into(),
      reference: None,
      destructive: Some(true),
      ..tool.clone()
    };
    references.listed(
      &owner,
      RoleTools {
        tools: vec![blocked, tool],
        ..RoleTools::default()
      },
    );
    let rows = &references.picker.as_ref().unwrap().groups["Studio"];
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].pick, pick);
    assert_eq!(references.picks(&owner), std::slice::from_ref(&pick));
    assert_eq!(references.picks(&other), &[pick]);
  }
}
