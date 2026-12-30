//! Provider credentials never enter the config. A failed keychain write retains the pending value for retry.

use std::collections::HashMap;

use gpui_kit::component::{Disableable as _, h_flex};
use gpui_kit::{Context, Div, IntoElement as _, ParentElement as _, SharedString, Styled as _, Task, div, px};
use noberro_session::provider::{self, PROVIDERS};
use noberro_session::secrets::keys;

use super::ui::{self, Tone};
use super::{SettingsTarget, SettingsView};

#[derive(Default)]
pub(super) struct ApiKeys(HashMap<&'static str, Key>);

#[derive(Clone)]
enum Change {
  Replace(String),
  Remove,
}

#[derive(Default)]
struct Key {
  task: Option<Task<()>>,
  pending: Option<Change>,
  message: Option<(String, Tone)>,
  removing: bool,
}

impl ApiKeys {
  pub(super) fn unsaved(&self) -> bool {
    self.0.values().any(|key| key.pending.is_some())
  }
}

impl SettingsView {
  fn paste_api_key(&mut self, id: &'static str, cx: &mut Context<Self>) {
    let key = self.keys.0.entry(id).or_default();
    let value = cx
      .read_from_clipboard()
      .and_then(|item| item.text())
      .unwrap_or_default();
    if value.trim().is_empty() {
      key.message = Some(("Copy an API key first.".into(), Tone::Bad));
      cx.notify();
      return;
    }
    key.pending = Some(Change::Replace(value.trim().to_owned()));
    self.update_api_key(id, cx);
  }

  fn update_api_key(&mut self, id: &'static str, cx: &mut Context<Self>) {
    let key = self.keys.0.entry(id).or_default();
    if key.task.is_some() {
      return;
    }
    let controller = self.model.read(cx).controller();
    let secrets = controller.secrets();
    let pending = key.pending.clone();
    key.removing = false;
    key.message = Some((
      if pending.is_some() {
        "Saving to Keychain..."
      } else {
        "Checking the key..."
      }
      .into(),
      Tone::Muted,
    ));
    let work = controller.spawn_blocking(move || {
      let slot = keys::api_key(id);
      match pending {
        Some(Change::Replace(value)) => secrets
          .set(&slot, Some(&value))
          .map(|()| Some(value))
          .map_err(|_| "Could not save to Keychain. Try again."),
        Some(Change::Remove) => secrets
          .set(&slot, None)
          .map(|()| None)
          .map_err(|_| "Could not remove the key. Try again."),
        None => Ok(secrets.get(&slot)),
      }
    });
    let controller = controller.clone();
    key.task = Some(cx.spawn(async move |this, cx| {
      let result = work.await.unwrap_or(Err("Keychain did not respond. Try again."));
      let status = match result {
        Err(error) => (error.to_owned(), Tone::Bad),
        Ok(value) => {
          let _ = this.update(cx, |view, cx| {
            let key = view.keys.0.entry(id).or_default();
            key.pending = None;
            view.error = None;
            key.message = Some(("Checking the key...".into(), Tone::Muted));
            view.model.read(cx).refresh_keys();
            cx.notify();
          });
          match value {
            Some(value) => match controller
              .spawn(async move { provider::voices(id, &value).await })
              .await
            {
              Ok(Ok(_)) => ("The key works.".to_owned(), Tone::Good),
              _ => (
                "Could not validate the key. Check the key and connection.".to_owned(),
                Tone::Bad,
              ),
            },
            None => ("No key saved.".to_owned(), Tone::Muted),
          }
        }
      };
      let _ = this.update(cx, |view, cx| {
        let key = view.keys.0.entry(id).or_default();
        key.message = Some(status);
        key.task = None;
        cx.notify();
      });
    }));
    cx.notify();
  }

  pub(super) fn keys_page(&self, cx: &Context<Self>) -> Vec<Div> {
    let rows = PROVIDERS
      .iter()
      .map(|provider| {
        let id = provider.id;
        let key = self.keys.0.get(id);
        let busy = key.is_some_and(|key| key.task.is_some());
        let retry = key.is_some_and(|key| key.pending.is_some()) && !busy;
        let removing = key.is_some_and(|key| key.removing);
        let saved = self.model.read(cx).has_key(id);
        let help = match saved {
          Some(true) => "Saved in Keychain.",
          Some(false) => "No key saved.",
          None => "Checking Keychain...",
        };
        let message = key.and_then(|key| key.message.as_ref());
        let paste = ui::button(
          SharedString::from(format!("paste-{id}")),
          if removing { "Keep" } else { "Paste" },
        )
        .disabled(busy)
        .on_click(cx.listener(move |view, _, _, cx| {
          if removing {
            view.keys.0.entry(id).or_default().removing = false;
            cx.notify();
          } else {
            view.paste_api_key(id, cx);
          }
        }));
        let validate = ui::button(
          SharedString::from(format!("validate-{id}")),
          if retry { "Retry" } else { "Validate" },
        )
        .disabled(busy || removing || (!retry && saved == Some(false)))
        .on_click(cx.listener(move |view, _, _, cx| view.update_api_key(id, cx)));
        let remove = ui::button(
          SharedString::from(format!("remove-{id}")),
          if retry {
            "Discard"
          } else if removing {
            "Confirm"
          } else {
            "Remove"
          },
        )
        .disabled(busy || (!retry && saved == Some(false)))
        .on_click(cx.listener(move |view, _, _, cx| {
          let key = view.keys.0.entry(id).or_default();
          if retry {
            key.pending = None;
            key.message = None;
            view.error = None;
          } else if removing {
            key.pending = Some(Change::Remove);
            view.update_api_key(id, cx);
          } else {
            key.removing = true;
          }
          cx.notify();
        }));
        let selected = matches!(&self.target, SettingsTarget::ApiKey(provider) if provider == id);
        let detail = if removing {
          ui::status("Remove this key for all profiles and writers?", Tone::Warning, cx)
        } else if let Some((text, tone)) = message.filter(|(_, tone)| *tone != Tone::Bad) {
          ui::status(text.clone(), *tone, cx)
        } else {
          ui::help(help, cx)
        };
        let error = message
          .filter(|(_, tone)| *tone == Tone::Bad)
          .map(|(text, _)| ui::status(text.clone(), Tone::Bad, cx));
        let row = ui::row_with_error(
          provider.name,
          Some(detail),
          h_flex().gap_2().child(paste).child(validate).child(remove),
          error,
        );
        div()
          .relative()
          .children(selected.then(|| {
            div()
              .absolute()
              .left(px(-10.0))
              .top_0()
              .bottom_0()
              .w(px(2.0))
              .bg(crate::window::accent(cx))
          }))
          .child(row)
          .into_any_element()
      })
      .collect();
    vec![ui::group(
      "",
      Some("Keys are shared by every assistant and writer on this Mac.".into()),
      rows,
      cx,
    )]
  }
}
