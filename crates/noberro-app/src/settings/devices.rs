//! The Devices page: whether paired devices (the iPhone app with its `CarPlay` scene, the Apple Watch app) can connect
//! and where they reach this Mac, extra addresses for pairing codes, pairing a device with a QR code, and the paired
//! devices with Remove. The store is read and written on tokio through `Controller`; the pairing token is in the QR
//! code only, never shown as text or logged.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::Link;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, IntoElement, ParentElement as _, Pixels,
  SharedString, Styled as _, Subscription, Task, WeakEntity, Window, canvas, div, fill, point, px, rgb, size,
};
use jiff::tz::TimeZone;
use noberro_remote::{Device, OfferState, QrMatrix, TailcatStatus};

use super::ui::{self, Tone};
use super::{Section, SettingsView};
use crate::app::RemoteStatus;
use crate::platform;

/// How often the paired devices are read while the page shows, so a pairing or removal made elsewhere (`noberro
/// pair`, `noberro devices remove`) shows.
const DEVICES_POLL: Duration = Duration::from_secs(2);
/// How often a shown pairing code is checked for a device.
const OFFER_POLL: Duration = Duration::from_secs(1);
/// The QR code's side, quiet zone included: large enough for a phone at arm's length.
const QR_SIDE: f32 = 264.0;
/// Light modules around the code, as the QR standard asks.
const QUIET_MODULES: usize = 4;
/// Width of the Remove and Add buttons.
const BUTTON_WIDTH: f32 = 80.0;

/// Where pairing a device is.
#[derive(Default)]
enum Pairing {
  /// No code.
  #[default]
  Idle,
  /// A code is being made.
  Making,
  /// A code is shown until it expires or a device pairs with it.
  Showing { qr: QrMatrix, instructions: SharedString },
  /// A device paired with the code.
  Paired(String),
  /// The code expired unused.
  Expired,
  /// No code could be made.
  Failed(String),
}

/// The Devices page's state.
pub struct DevicesPane {
  host_input: Entity<InputState>,
  host_error: Option<String>,
  devices: Option<Result<Vec<Device>, String>>,
  poll: Option<Task<()>>,
  pairing: Pairing,
  pair_task: Option<Task<()>>,
  remove_task: Option<Task<()>>,
  remove_error: Option<String>,
}

impl DevicesPane {
  pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    Self {
      host_input: cx.new(|cx| InputState::new(window, cx).placeholder("studio.tail1234.ts.net")),
      host_error: None,
      devices: None,
      poll: None,
      pairing: Pairing::Idle,
      pair_task: None,
      remove_task: None,
      remove_error: None,
    }
  }
}

pub fn subscribe(devices: &DevicesPane, window: &Window, cx: &mut Context<SettingsView>) -> Vec<Subscription> {
  vec![cx.subscribe_in(
    &devices.host_input,
    window,
    |view, _, event: &InputEvent, window, cx| {
      if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
        view.commit_host(Some(window), cx);
      }
    },
  )]
}

impl SettingsView {
  /// Reads the paired devices every few seconds while the Devices page shows, and stops otherwise.
  pub(super) fn sync_devices(&mut self, cx: &Context<Self>) {
    if self.section != Section::Devices {
      self.devices.poll = None;
      return;
    }
    if self.devices.poll.is_some() {
      return;
    }
    let controller = self.model.read(cx).controller().clone();
    self.devices.poll = Some(cx.spawn(async move |this, cx| {
      loop {
        let Ok(read) = controller.paired_devices().await else {
          return;
        };
        let updated = this.update(cx, |view, cx| {
          if view.devices.devices.as_ref() != Some(&read) {
            view.devices.devices = Some(read);
            cx.notify();
          }
        });
        if updated.is_err() {
          return;
        }
        cx.background_executor().timer(DEVICES_POLL).await;
      }
    }));
  }

  /// Reads the paired devices once, after this page changed them.
  fn reload_devices(&self, cx: &Context<Self>) {
    let read = self.model.read(cx).controller().paired_devices();
    cx.spawn(async move |this, cx| {
      if let Ok(read) = read.await {
        let _ = this.update(cx, |view, cx| {
          view.devices.devices = Some(read);
          cx.notify();
        });
      }
    })
    .detach();
  }

  /// Adds the address typed in the field to `[remote] hosts`; blank adds nothing.
  pub(super) fn commit_host(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
    let text = self.devices.host_input.read(cx).value().trim().to_owned();
    if text.is_empty() {
      self.devices.host_error = None;
      cx.notify();
      return;
    }
    if text.contains(char::is_whitespace) || text.contains('/') {
      self.devices.host_error = Some(format!("{text} is not an address or host name."));
      cx.notify();
      return;
    }
    self.devices.host_error = None;
    if let Some(window) = window {
      self
        .devices
        .host_input
        .update(cx, |input, cx| input.set_value("", window, cx));
    }
    let known = self
      .model
      .read(cx)
      .config()
      .remote
      .hosts
      .iter()
      .any(|host| host.eq_ignore_ascii_case(&text));
    if !known {
      self
        .model
        .update(cx, |model, cx| model.edit(|config| config.remote.hosts.push(text), cx));
    }
    cx.notify();
  }

  fn remove_host(&self, host: &str, cx: &mut Context<Self>) {
    let host = host.to_owned();
    self.model.update(cx, |model, cx| {
      model.edit(|config| config.remote.hosts.retain(|known| *known != host), cx);
    });
  }

  /// A code made before a listener restart can name the wrong addresses or lack the new Tailcat invitation.
  pub(super) fn sync_pairing(&mut self, cx: &Context<Self>) {
    if !matches!(self.model.read(cx).remote_status(), RemoteStatus::Listening(_)) {
      self.devices.pair_task = None;
      self.devices.pairing = Pairing::Idle;
    }
  }

  /// Makes a pairing code and watches it until a device pairs or it expires.
  fn pair(&mut self, cx: &mut Context<Self>) {
    let controller = self.model.read(cx).controller().clone();
    let making = controller.make_offer();
    self.devices.pairing = Pairing::Making;
    self.devices.pair_task = Some(cx.spawn(async move |this, cx| {
      let made = making
        .await
        .map_err(|_| "The listener stopped. Try again.".to_owned())
        .and_then(|made| made)
        .and_then(|code| code.offer.qr().map(|qr| (code, qr)).map_err(|error| error.to_string()));
      let code = match made {
        Ok((code, qr)) => {
          let until = code
            .offer
            .expires_at
            .to_zoned_datetime(TimeZone::system())
            .strftime("%H:%M")
            .to_string();
          let instructions = if code.uses_tailcat() {
            format!("Scan on Wi-Fi or cellular before {until}.")
          } else {
            format!("Local network or VPN only. Scan before {until}.")
          };
          let shown = this.update(cx, |view, cx| {
            view.devices.pairing = Pairing::Showing {
              qr,
              instructions: instructions.into(),
            };
            cx.notify();
          });
          if shown.is_err() {
            return;
          }
          code
        }
        Err(error) => {
          let _ = this.update(cx, |view, cx| {
            view.devices.pairing = Pairing::Failed(error);
            cx.notify();
          });
          return;
        }
      };
      loop {
        cx.background_executor().timer(OFFER_POLL).await;
        let Ok(state) = controller.offer_state(code.offer.id.clone()).await else {
          return;
        };
        let pairing = match state {
          Ok(OfferState::Pending) | Err(_) => continue,
          Ok(OfferState::Paired { name, .. }) => Pairing::Paired(name),
          Ok(OfferState::Expired) => Pairing::Expired,
        };
        let _ = this.update(cx, |view, cx| {
          view.devices.pairing = pairing;
          view.reload_devices(cx);
          cx.notify();
        });
        return;
      }
    }));
    cx.notify();
  }

  /// Unpairs `device` once the person confirms.
  fn confirm_remove(&mut self, device: &Device, cx: &Context<Self>) {
    let controller = self.model.read(cx).controller().clone();
    let (id, name) = (device.id.clone(), device.name.clone());
    let detail =
      format!("{name} will disconnect from this Mac. Your conversation stays saved. Pair it again to use it.");
    // The alert runs a nested event loop: ask from a task, outside this update.
    self.devices.remove_task = Some(cx.spawn(async move |this, cx| {
      if !platform::confirm(&format!("Remove {name}?"), &detail, "Remove", "Cancel") {
        return;
      }
      let removed = controller
        .remove_device(id)
        .await
        .map_err(|error| error.to_string())
        .and_then(|removed| removed);
      let _ = this.update(cx, |view, cx| {
        view.devices.remove_error = removed.err().map(|error| format!("Could not remove {name}: {error}"));
        view.reload_devices(cx);
        cx.notify();
      });
    }));
  }

  pub(super) fn devices_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let model = self.model.read(cx);
    let config = model.config();
    let enabled = config.remote.enabled;
    let (text, tone): (SharedString, Tone) = match (enabled, model.remote_status()) {
      (false, _) | (_, RemoteStatus::Off) => ("Off: paired devices cannot reach this Mac.".into(), Tone::Muted),
      (true, RemoteStatus::Starting) => ("Starting".into(), Tone::Muted),
      (true, RemoteStatus::Listening(address)) => (format!("Devices reach this Mac at {address}.").into(), Tone::Good),
      (true, RemoteStatus::Failed(error)) => (format!("Cannot listen: {error}").into(), Tone::Bad),
    };
    let switch_model = self.model.clone();
    let connect = ui::row(
      "Let paired devices connect",
      Some(ui::status(text, tone, cx)),
      ui::switch("remote", "Let paired devices connect", enabled, true, move |on, cx| {
        switch_model.update(cx, |model, cx| model.edit(|config| config.remote.enabled = on, cx));
      }),
    );
    let (status, tone) = match (enabled, config.remote.tailcat, model.remote_status()) {
      (false, _, _) => ("Turn on paired devices first.", Tone::Muted),
      (_, false, _) => ("Off", Tone::Muted),
      (_, _, RemoteStatus::Failed(_)) => ("Unavailable until this Mac can listen.", Tone::Bad),
      _ => match model.tailcat_status() {
        TailcatStatus::Off => ("Starting", Tone::Muted),
        TailcatStatus::Starting => ("Connecting", Tone::Muted),
        TailcatStatus::Ready => ("Ready", Tone::Good),
        TailcatStatus::Failed => (
          "Unavailable. Check the Tailcat helper, then turn Tailcat off and on.",
          Tone::Bad,
        ),
      },
    };
    let tailcat_model = self.model.clone();
    let learn_more = Link::new("tailcat-learn-more")
      .href("https://tailscale.com/tailcat")
      .open_with(|url, _, _, cx| cx.open_url(url))
      .accessibility_label("Learn more about Tailcat")
      .text_xs()
      .text_color(cx.theme().link)
      .text_decoration_1()
      .cursor_pointer()
      .child("Learn more");
    let tailcat = ui::row(
      "Tailcat (experimental)",
      Some(
        v_flex()
          .child(ui::help(
            "Use Noberro on your iPhone from anywhere, without opening ports or setting up a VPN.",
            cx,
          ))
          .child(
            h_flex()
              .gap_1()
              .child(ui::help(
                "Tailcat uses Tailscale's public relays to connect your devices securely.",
                cx,
              ))
              .child(learn_more),
          )
          .child(ui::status(status, tone, cx)),
      ),
      ui::switch(
        "tailcat",
        "Enable Tailcat",
        config.remote.tailcat,
        enabled,
        move |on, cx| {
          tailcat_model.update(cx, |model, cx| model.edit(|config| config.remote.tailcat = on, cx));
        },
      ),
    );
    let listening = matches!(model.remote_status(), RemoteStatus::Listening(_));
    let connection = ui::group(
      "Remote access",
      Some("With Tailcat off, pair over your local network or VPN. Apple Watch always connects directly.".into()),
      vec![connect, tailcat, self.pair_block(this, enabled, listening, cx)],
      cx,
    );
    let addresses = ui::group("Network", None, vec![self.hosts_block(this, cx)], cx);
    let paired = ui::group(
      "Paired devices",
      Some("Paired devices can read and clear the shared conversation and use all of Noberro's tools.".into()),
      self.device_rows(this, cx),
      cx,
    );
    vec![connection, paired, addresses]
  }

  fn hosts_block(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let hosts = &self.model.read(cx).config().remote.hosts;
    let (text, tone): (SharedString, Tone) = self.devices.host_error.as_ref().map_or_else(
      || {
        (
          "New pairing codes list these before this Mac's own addresses.".into(),
          Tone::Muted,
        )
      },
      |error| (error.clone().into(), Tone::Bad),
    );
    let add = ui::button("add-host", "Add").w(px(BUTTON_WIDTH)).on_click({
      let this = this.clone();
      move |_, window, cx| {
        let _ = this.update(cx, |view, cx| view.commit_host(Some(window), cx));
      }
    });
    let mut list = v_flex().gap_2();
    for (index, host) in hosts.iter().enumerate() {
      let this = this.clone();
      let remove = host.clone();
      list = list.child(
        h_flex()
          .gap_2()
          .items_center()
          .child(div().flex_1().min_w_0().text_sm().truncate().child(host.clone()))
          .child(
            ui::button(SharedString::from(format!("remove-host-{index}")), "Remove")
              .w(px(BUTTON_WIDTH))
              .on_click(move |_, _, cx| {
                let _ = this.update(cx, |view, cx| view.remove_host(&remove, cx));
              }),
          ),
      );
    }
    list = list.child(
      h_flex()
        .gap_2()
        .items_center()
        .child(
          div()
            .flex_1()
            .min_w_0()
            .child(Input::new(&self.devices.host_input).aria_label("Extra address")),
        )
        .child(add),
    );
    ui::block("Extra addresses", Some(ui::status(text, tone, cx)), None, list)
  }

  fn pair_block(&self, this: &WeakEntity<Self>, enabled: bool, ready: bool, cx: &App) -> AnyElement {
    let (text, tone): (SharedString, Tone) = match (&self.devices.pairing, enabled) {
      (Pairing::Showing { instructions, .. }, _) => (instructions.clone(), Tone::Muted),
      (Pairing::Paired(name), _) => (format!("Paired with {name}.").into(), Tone::Good),
      (Pairing::Making, _) => ("Making a code".into(), Tone::Muted),
      (Pairing::Expired, _) => ("The code expired. Make a new one.".into(), Tone::Bad),
      (Pairing::Failed(error), _) => (format!("Could not make a code: {error}").into(), Tone::Bad),
      (Pairing::Idle, false) => ("Allow connections above to pair a device.".into(), Tone::Muted),
      (Pairing::Idle, true) if !ready => ("Waiting for remote access to be ready.".into(), Tone::Muted),
      (Pairing::Idle, true) => ("Scan a QR code with Noberro on iPhone.".into(), Tone::Muted),
    };
    let label = match self.devices.pairing {
      Pairing::Idle => "Pair",
      _ => "New code",
    };
    let busy = matches!(self.devices.pairing, Pairing::Making);
    let button = ui::button("pair", label)
      .w(px(BUTTON_WIDTH + 16.0))
      .disabled(!ready || busy)
      .on_click({
        let this = this.clone();
        move |_, _, cx| {
          let _ = this.update(cx, Self::pair);
        }
      });
    let body = match &self.devices.pairing {
      Pairing::Showing { qr, .. } => Some(qr_code(qr).into_any_element()),
      Pairing::Paired(name) => Some(paired_mark(name, cx).into_any_element()),
      _ => None,
    };
    let status = Some(ui::status(text, tone, cx));
    if let Some(body) = body {
      ui::block(
        "Pair a device",
        status,
        Some(button.into_any_element()),
        h_flex().justify_center().child(body),
      )
    } else {
      ui::row("Pair a device", status, button)
    }
  }

  fn device_rows(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<AnyElement> {
    let mut rows = match &self.devices.devices {
      None => vec![ui::note_row("Reading the paired devices", cx)],
      Some(Err(error)) => vec![ui::note_row(format!("Could not read the paired devices: {error}"), cx)],
      Some(Ok(devices)) if devices.is_empty() => vec![ui::note_row("No devices are paired yet.", cx)],
      Some(Ok(devices)) => devices
        .iter()
        .map(|device| {
          let paired = device
            .paired_at
            .to_zoned_datetime(TimeZone::system())
            .strftime("%b %-d, %Y")
            .to_string();
          let detail = format!("{}, paired {paired}", device.platform.label());
          let this = this.clone();
          let target = device.clone();
          ui::row(
            device.name.clone(),
            Some(ui::status(detail, Tone::Muted, cx)),
            ui::button(SharedString::from(format!("remove-device-{}", device.id)), "Remove")
              .w(px(BUTTON_WIDTH))
              .on_click(move |_, _, cx| {
                let _ = this.update(cx, |view, cx| view.confirm_remove(&target, cx));
              }),
          )
        })
        .collect(),
    };
    if let Some(error) = &self.devices.remove_error {
      rows.push(ui::row("Remove", Some(ui::status(error.clone(), Tone::Bad, cx)), div()));
    }
    rows
  }
}

/// The QR code, dark on white whatever the theme (a scanner needs that contrast), with its quiet zone, at
/// [`QR_SIDE`]. Each row's runs of dark modules are one rectangle each, on whole pixels.
fn qr_code(qr: &QrMatrix) -> impl IntoElement {
  let qr = qr.clone();
  div().py_2().child(
    canvas(
      |_, _, _| (),
      move |bounds: Bounds<Pixels>, (), window, _| {
        window.paint_quad(fill(bounds, rgb(0x00ff_ffff)));
        let side = qr.size + 2 * QUIET_MODULES;
        let module = (f32::from(bounds.size.width) / count(side)).floor().max(1.0);
        let inset = module.mul_add(-count(qr.size), f32::from(bounds.size.width)) / 2.0;
        for y in 0..qr.size {
          let mut x = 0;
          while x < qr.size {
            if !qr.dark(x, y) {
              x += 1;
              continue;
            }
            let start = x;
            while x < qr.size && qr.dark(x, y) {
              x += 1;
            }
            let origin = point(
              bounds.origin.x + px(module.mul_add(count(start), inset)),
              bounds.origin.y + px(module.mul_add(count(y), inset)),
            );
            let run = size(px(module * count(x - start)), px(module));
            window.paint_quad(fill(Bounds::new(origin, run), rgb(0x0000_0000)));
          }
        }
      },
    )
    .size(px(QR_SIDE)),
  )
}

/// Where the code was, once a device paired with it.
fn paired_mark(name: &str, cx: &App) -> Div {
  h_flex()
    .py_2()
    .gap_2()
    .items_center()
    .child(Icon::new(IconName::CircleCheck).size_5().text_color(cx.theme().success))
    .child(div().text_sm().child(format!("{name} is paired.")))
}

/// A module count as pixels' arithmetic: a QR code has at most 177 modules a side, exact in `f32`.
fn count(modules: usize) -> f32 {
  u16::try_from(modules).map_or(f32::MAX, f32::from)
}
