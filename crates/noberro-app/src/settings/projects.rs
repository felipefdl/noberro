//! The Projects page: Noberro searches these folders by project name. Only immediate subfolders with a `.git`
//! file or directory qualify.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, h_flex};
use gpui_kit::{
  App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, PathPromptOptions, SharedString,
  StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, div,
};

use super::ui::{self, Tone};
use super::{SettingsTarget, SettingsView};
use noberro_session::ProfileConfig;

pub(super) struct ProjectsPane {
  home: Option<PathBuf>,
  picker: Option<Task<()>>,
  message: Option<(&'static str, Tone)>,
}

impl ProjectsPane {
  pub(super) const fn new(home: Option<PathBuf>) -> Self {
    Self {
      home,
      picker: None,
      message: None,
    }
  }

  /// Compare paths under home by their suffix, whether written as `~/...` or picked as an absolute path.
  fn key<'a>(&self, path: &'a Path) -> &'a Path {
    let Some(home) = &self.home else {
      return path;
    };
    path
      .strip_prefix(home)
      .or_else(|_| path.strip_prefix("~"))
      .unwrap_or(path)
  }

  fn additions(&self, folders: &[String], picked: &[PathBuf]) -> Result<Vec<String>, &'static str> {
    let mut seen: HashSet<_> = folders.iter().map(|folder| self.key(Path::new(folder))).collect();
    picked
      .iter()
      .filter(|path| seen.insert(self.key(path)))
      .map(|path| {
        path
          .to_str()
          .map(str::to_owned)
          .ok_or("Choose folders with UTF-8 paths.")
      })
      .collect()
  }
}

impl SettingsView {
  fn choose_project_folders(&mut self, cx: &mut Context<Self>) {
    if self.projects.picker.is_some() {
      return;
    }
    let selection = cx.prompt_for_paths(PathPromptOptions {
      files: false,
      directories: true,
      multiple: true,
      prompt: Some("Add".into()),
    });
    self.projects.message = None;
    let target = self.target.clone();
    self.projects.picker = Some(cx.spawn(async move |this, cx| {
      let result = selection.await;
      let _ = this.update(cx, |view, cx| {
        view.projects.picker = None;
        if view.target != target {
          return;
        }
        match result {
          Ok(Ok(Some(paths))) => view.add_project_folders(&paths, cx),
          Ok(Ok(None)) => {}
          Ok(Err(_)) | Err(_) => {
            view.projects.message = Some(("Could not open the folder picker. Try again.", Tone::Bad));
          }
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn add_project_folders(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
    let SettingsTarget::Herdr(id) = &self.target else {
      return;
    };
    let Some(profile) = self.model.read(cx).config().profile(id) else {
      return;
    };
    let current = &profile.herdr.project_folders;
    match self.projects.additions(current, paths) {
      Err(error) => self.projects.message = Some((error, Tone::Bad)),
      Ok(added) if added.is_empty() => self.projects.message = Some(("Already in the list.", Tone::Muted)),
      Ok(added) => {
        let id = id.clone();
        self.save(
          "folders",
          |config| {
            config.profile_mut(&id)?.herdr.project_folders.extend(added);
            Ok(())
          },
          cx,
        );
      }
    }
  }

  fn remove_project_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
    self.projects.message = None;
    let SettingsTarget::Herdr(id) = &self.target else {
      return;
    };
    let projects = &self.projects;
    let key = projects.key(Path::new(folder));
    let result = self.model.update(cx, |model, cx| {
      model.edit(
        |config| {
          config
            .profile_mut(id)?
            .herdr
            .project_folders
            .retain(|known| projects.key(Path::new(known)) != key);
          Ok(())
        },
        cx,
      )
    });
    if let Err(error) = result {
      self.problems.insert("folders".into(), error);
    } else {
      self.problems.remove("folders");
    }
    cx.notify();
  }

  pub(super) fn projects_page(&self, profile: &ProfileConfig, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let (status, tone) = self
      .projects
      .message
      .unwrap_or(("For ~/Projects/billing, add ~/Projects.", Tone::Muted));
    let add = ui::button("add-project-folders", "Add folders...")
      .disabled(self.projects.picker.is_some())
      .on_click({
        let this = this.clone();
        move |_, _, cx| {
          let _ = this.update(cx, Self::choose_project_folders);
        }
      });
    let mut rows = vec![ui::row_with_error(
      "Start an agent by project name",
      Some(ui::status(status, tone, cx)),
      add,
      self.problem("folders", cx),
    )];
    let mut seen = HashSet::new();
    for folder in &profile.herdr.project_folders {
      if !seen.insert(self.projects.key(Path::new(folder))) {
        continue;
      }
      let path = SharedString::from(folder.clone());
      let tooltip = path.clone();
      let this = this.clone();
      rows.push(
        h_flex()
          .id(path.clone())
          .w_full()
          .py_3p5()
          .gap_5()
          .items_center()
          .child(
            div()
              .id("path")
              .flex_1()
              .min_w_0()
              .text_sm()
              .overflow_hidden()
              .whitespace_nowrap()
              .text_ellipsis_middle()
              .child(path.clone())
              .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
          )
          .child(
            ui::button("remove-project-folder", "Remove")
              .accessibility_label(format!("Remove {path} from search folders"))
              .on_click(move |_, _, cx| {
                let _ = this.update(cx, |view, cx| view.remove_project_folder(&path, cx));
              }),
          )
          .into_any_element(),
      );
    }
    vec![ui::group(
      "Search folders",
      Some(
        "Say or type \"Start an agent in billing\" even if the project isn't open in Herdr. \
         Noberro searches only direct subfolders with a .git file or folder. \
         Removing a folder here doesn't delete files."
          .into(),
      ),
      rows,
      cx,
    )]
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn picking_a_listed_folder_and_its_subfolder_adds_only_the_subfolder_once() {
    let home = PathBuf::from("/home/jordan");
    let projects = home.join("Projects");
    let studio = projects.join("studio");
    let pane = ProjectsPane::new(Some(home));
    assert_eq!(
      pane.additions(&["~/Projects/".to_owned()], &[projects, studio.clone(), studio.clone()]),
      Ok(vec![studio.display().to_string()])
    );
  }
}
