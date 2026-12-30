//! Shared app preferences, independent of every assistant and writer.

use super::SettingsView;
use super::fields::Field;
use super::ui::{self, Tone};
use crate::platform::{self, LoginItem};
use gpui_kit::component::h_flex;
use gpui_kit::{AnyElement, App, Context, Div, ParentElement as _, SharedString, Styled as _, Task, WeakEntity};

pub(super) struct General {
  login: LoginItem,
  login_error: Option<String>,
  login_task: Option<Task<()>>,
}

impl Default for General {
  fn default() -> Self {
    Self {
      login: LoginItem::Off,
      login_error: None,
      login_task: None,
    }
  }
}

impl SettingsView {
  pub(super) fn refresh_login(&mut self, cx: &Context<Self>) {
    let read = self.model.read(cx).controller().spawn_blocking(platform::login_item);
    self.general.login_task = Some(cx.spawn(async move |this, cx| {
      if let Ok(login) = read.await {
        let _ = this.update(cx, |view, cx| {
          view.general.login = login;
          cx.notify();
        });
      }
    }));
  }

  fn set_login(&mut self, on: bool, cx: &Context<Self>) {
    let controller = self.model.read(cx).controller();
    let change = controller.spawn_blocking(move || platform::set_login_item(on).map(|()| platform::login_item()));
    self.general.login_error = None;
    self.general.login_task = Some(cx.spawn(async move |this, cx| {
      let changed = change.await;
      let _ = this.update(cx, |view, cx| {
        match changed {
          Ok(Ok(login)) => view.general.login = login,
          Ok(Err(error)) => view.general.login_error = Some(error),
          Err(error) => view.general.login_error = Some(error.to_string()),
        }
        cx.notify();
      });
    }));
  }

  pub(super) fn app_page(&self, cx: &Context<Self>) -> Vec<Div> {
    let app = &self.model.read(cx).config().app;
    let behavior = vec![
      self.login_row(&cx.weak_entity(), cx),
      self.toggle(
        "Show the floating panel",
        "See captions during voice.",
        (app.hud, true),
        |config, on| {
          config.app.hud = on;
          Ok(())
        },
        cx,
      ),
      self.setting(
        "Pause media while talking",
        "Requires Accessibility access to resume playback.",
        ui::switch(
          "pause-media",
          "Pause media while talking",
          app.pause_media && platform::MEDIA_PAUSE_AVAILABLE,
          platform::MEDIA_PAUSE_AVAILABLE,
          {
            let this = cx.weak_entity();
            move |on, cx| {
              let _ = this.update(cx, |view, cx| {
                if view
                  .save(
                    "Pause media while talking",
                    |config| {
                      config.app.pause_media = on;
                      Ok(())
                    },
                    cx,
                  )
                  .is_some()
                  && on
                {
                  drop(
                    view
                      .model
                      .read(cx)
                      .controller()
                      .spawn_blocking(platform::request_media_key_access),
                  );
                }
              });
            }
          },
        ),
        cx,
      ),
    ];
    let address = self.text_row(
      Field::Address,
      if self.model.read(cx).config().endpoint.bind.ip().is_loopback() {
        "All profiles share this address. Only this Mac can reach it."
      } else {
        "Other computers can reach this address for all profiles."
      },
      cx,
    );
    let debug = self.toggle(
      "Debug logs",
      "Record conversations, tool calls and MCP requests.",
      (app.debug_logs, true),
      |config, on| {
        config.app.debug_logs = on;
        Ok(())
      },
      cx,
    );
    vec![
      ui::group("Startup and voice", None, behavior, cx),
      ui::group("Advanced", None, vec![address, debug], cx),
    ]
  }
  fn login_row(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let login = &self.general.login;
    let (text, tone): (SharedString, Tone) = match login {
      LoginItem::On | LoginItem::Off => ("Open Noberro in the menu bar.".into(), Tone::Muted),
      LoginItem::NeedsApproval => ("Allow Noberro in Login Items to finish.".into(), Tone::Bad),
      LoginItem::Unavailable => ("Available when Noberro runs as an app.".into(), Tone::Muted),
    };
    let on = matches!(login, LoginItem::On | LoginItem::NeedsApproval);
    let approve = (*login == LoginItem::NeedsApproval)
      .then(|| ui::button("login-items", "Open Login Items").on_click(|_, _, _| platform::open_login_items_settings()));
    let this = this.clone();
    ui::row_with_error(
      "Launch at login",
      Some(ui::status(text, tone, cx)),
      h_flex().gap_2().items_center().children(approve).child(ui::switch(
        "launch-at-login",
        "Launch at login",
        on,
        *login != LoginItem::Unavailable,
        move |on, cx| {
          let _ = this.update(cx, |view, cx| view.set_login(on, cx));
        },
      )),
      self
        .general
        .login_error
        .as_ref()
        .map(|error| ui::status(error.clone(), Tone::Bad, cx)),
    )
  }
}
