//! The About page: the version, and where the app's own update stands.

use gpui_kit::component::Disableable as _;
use gpui_kit::{App, Div, ParentElement as _, SharedString, Styled as _, div, px};

use super::SettingsView;
use super::ui::{self, Tone};
use crate::state::Update;
use crate::tray::APP_NAME;

/// Holds either label, so the button keeps its size when an update is ready.
const BUTTON_WIDTH: f32 = 160.0;

impl SettingsView {
  pub(super) fn about_page(&self, cx: &App) -> Vec<Div> {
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
    vec![ui::group(
      APP_NAME,
      None,
      vec![
        ui::row("Version", None, div().text_sm().child(env!("CARGO_PKG_VERSION"))),
        ui::row("Updates", Some(ui::status(text, tone, cx)), button),
      ],
      cx,
    )]
  }
}
