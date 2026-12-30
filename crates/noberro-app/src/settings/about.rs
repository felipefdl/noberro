//! App identity, updates, project links and the system details needed for a bug report.

use std::env::consts::ARCH;

use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, ClipboardItem, Div, FontWeight, ParentElement as _, SharedString, Styled as _, div, img, px,
};

use super::SettingsView;
use super::ui::{self, Tone};
use crate::icons::APP_ICON;
use crate::state::Update;
use crate::tray::APP_NAME;
use crate::{logs, platform};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const COMPUTER: &str = if cfg!(target_os = "macos") {
  "This Mac"
} else {
  "This computer"
};

/// Holds either label, so the button keeps its size when an update is ready.
const BUTTON_WIDTH: f32 = 160.0;

impl SettingsView {
  pub(super) fn about_page(&self, cx: &App) -> Vec<Div> {
    let links = project_links(REPOSITORY)
      .into_iter()
      .map(|(label, url)| {
        let address = url.strip_prefix("https://").unwrap_or(&url).to_owned();
        let open = ui::button(label, "Open")
          .accessibility_label(format!("Open {label}"))
          .on_click(move |_, _, cx| cx.open_url(&url));
        ui::row(label, Some(ui::help(address, cx)), open)
      })
      .collect();
    vec![
      identity(cx),
      ui::group("Updates", None, vec![self.update_row(cx)], cx),
      ui::group("Links", None, links, cx),
      ui::group(
        COMPUTER,
        Some(concat!(env!("CARGO_PKG_LICENSE"), " license · Copyright © 2026 Felipe Lima").into()),
        system_rows(cx),
        cx,
      ),
    ]
  }

  fn update_row(&self, cx: &App) -> AnyElement {
    let update = &self.model.read(cx).state().read(cx).update;
    let (text, tone): (SharedString, Tone) = match update {
      Update::Off => ("This build does not update itself.".into(), Tone::Muted),
      Update::Idle => ("Noberro also checks on its own every four hours.".into(), Tone::Muted),
      Update::Checking => ("Checking. A newer version downloads right away.".into(), Tone::Muted),
      Update::Current => ("Noberro is up to date.".into(), Tone::Good),
      Update::Failed(reason) => (reason.clone().into(), Tone::Bad),
      Update::Ready(version) => (
        format!("Version {version} is installed. Restart to use it.").into(),
        Tone::Good,
      ),
    };
    let ready = update.ready().is_some();
    let model = self.model.clone();
    let button = ui::button("update", if ready { "Restart" } else { "Check for updates" })
      .w(px(BUTTON_WIDTH))
      .disabled(matches!(update, Update::Off | Update::Checking))
      .on_click(move |_, _, cx| {
        model.update(cx, |model, cx| {
          if ready {
            model.restart_to_update(cx);
          } else {
            model.check_for_updates(cx);
          }
        });
      });
    ui::row("Update status", Some(ui::status(text, tone, cx)), button)
  }
}

fn identity(cx: &App) -> Div {
  let text = v_flex()
    .flex_1()
    .min_w_0()
    .gap_1()
    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(APP_NAME))
    .child(
      div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .truncate()
        .child("Talk to your assistants and turn spoken ideas into drafts."),
    )
    .child(ui::help(format!("Version {VERSION}"), cx));
  h_flex()
    .flex_none()
    .items_center()
    .gap_4()
    // The 512 px artwork has 50 transparent pixels on each side. Align the visible 72 px icon.
    .child(img(APP_ICON).size(px(90.0)).m(px(-9.0)).flex_none())
    .child(text)
}

fn project_links(repository: &str) -> [(&'static str, String); 3] {
  let base = repository.trim_end_matches('/');
  [
    ("Source code", base.to_owned()),
    ("Release notes", format!("{base}/releases")),
    ("Report a problem", format!("{base}/issues/new")),
  ]
}

fn system_rows(cx: &App) -> Vec<AnyElement> {
  let os = platform::os_version();
  let architecture = match (std::env::consts::OS, ARCH) {
    ("macos", "aarch64") => "Apple silicon",
    ("macos", "x86_64") => "Intel",
    _ => ARCH,
  };
  let mut rows = vec![
    ui::row("Operating system", Some(ui::help(os.clone(), cx)), div()),
    ui::row("Architecture", Some(ui::help(architecture, cx)), div()),
  ];
  if let Some(folder) = logs::dir() {
    rows.push(ui::row(
      "Log folder",
      Some(ui::help(folder.display().to_string(), cx)),
      ui::button("open-logs", "Open")
        .accessibility_label("Open log folder")
        .on_click(move |_, _, cx| cx.open_with_system(&folder)),
    ));
  }
  rows.push(ui::row(
    "Bug report",
    Some(ui::help("App version, operating system and architecture.", cx)),
    ui::button("copy-details", "Copy details").on_click(move |_, _, cx| {
      cx.write_to_clipboard(ClipboardItem::new_string(details(VERSION, &os, ARCH)));
    }),
  ));
  rows
}

fn details(version: &str, os: &str, architecture: &str) -> String {
  format!("{APP_NAME} {version}\n{os}\nArchitecture: {architecture}")
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn bug_report_copies_only_version_os_and_architecture() {
    assert_eq!(
      details(VERSION, "macOS 15.3.1", "aarch64"),
      format!("Noberro {VERSION}\nmacOS 15.3.1\nArchitecture: aarch64")
    );
  }

  #[test]
  fn project_links_follow_the_repository_without_duplicate_slashes() {
    let [source, releases, issue] = project_links("https://github.com/studio/assistant/");
    assert_eq!(source.1, "https://github.com/studio/assistant");
    assert_eq!(releases.1, "https://github.com/studio/assistant/releases");
    assert_eq!(issue.1, "https://github.com/studio/assistant/issues/new");
  }
}
