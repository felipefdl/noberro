//! External app access. Settings never has to hold a bearer token.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use gpui_kit::{ClipboardItem, Context, Task};
use noberro_agents::ExternalTools;
use noberro_mcp_server::setup::Harness;
use noberro_session::secrets::EndpointToken;
use noberro_session::{EditError, ProfileConfig, ProfileId};

use super::AppModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointStatus<'a> {
  Off,
  Starting,
  Listening(SocketAddr),
  Failed(&'a str),
}

pub fn no_tools_reason(profile: &ProfileConfig) -> Option<&'static str> {
  if profile.offers_ask() || profile.offers_direct() {
    return None;
  }
  Some(match profile.endpoint.tools {
    ExternalTools::Agents => "Turn on Herdr to offer direct tools.",
    ExternalTools::All => "Herdr is off. Read only excludes Ask.",
    ExternalTools::Ask if profile.endpoint.read_only => "Read only excludes Ask.",
    ExternalTools::Ask => "Herdr is read only, so apps can't use Ask.",
  })
}

fn reachable(bind: SocketAddr) -> SocketAddr {
  match bind {
    SocketAddr::V4(v4) if v4.ip().is_unspecified() => SocketAddr::from((Ipv4Addr::LOCALHOST, v4.port())),
    SocketAddr::V6(v6) if v6.ip().is_unspecified() => SocketAddr::from((Ipv6Addr::LOCALHOST, v6.port())),
    other => other,
  }
}

enum TokenAction {
  Copy,
  Rotate,
  Setup(Harness),
}

impl AppModel {
  pub fn endpoint_status(&self, id: &ProfileId) -> EndpointStatus<'_> {
    if !self.applied.profile(id).is_some_and(|p| p.endpoint.enabled) {
      return EndpointStatus::Off;
    }
    if self.token_errors.contains(id) {
      return EndpointStatus::Failed("Could not access this profile's token. Check Keychain or rotate the token.");
    }
    match &self.endpoint {
      None => EndpointStatus::Starting,
      Some(Ok(addr)) => EndpointStatus::Listening(*addr),
      Some(Err(error)) => EndpointStatus::Failed(error),
    }
  }

  pub fn client_endpoint(&self) -> String {
    let address = match self.endpoint {
      Some(Ok(address)) => address,
      _ => self.applied.endpoint.bind,
    };
    format!("http://{}/mcp", reachable(address))
  }

  pub fn copy_token(&mut self, id: &ProfileId, cx: &mut Context<Self>) -> Task<Result<(), String>> {
    self.token_action(id, TokenAction::Copy, cx)
  }

  pub fn rotate_token(&mut self, id: &ProfileId, cx: &mut Context<Self>) -> Task<Result<(), String>> {
    self.token_action(id, TokenAction::Rotate, cx)
  }

  pub fn copy_setup(&mut self, id: &ProfileId, harness: Harness, cx: &mut Context<Self>) -> Task<Result<(), String>> {
    self.token_action(id, TokenAction::Setup(harness), cx)
  }

  fn token_action(&mut self, id: &ProfileId, action: TokenAction, cx: &mut Context<Self>) -> Task<Result<(), String>> {
    self.follow_file(cx);
    if !self.writable() {
      return Task::ready(Err("Settings are read-only.".into()));
    }
    if self.applied.profile(id).is_none() {
      return Task::ready(Err(EditError::ProfileMissing.to_string()));
    }
    // A delayed token creation must not undo a profile deletion, even if the view drops its task.
    let Ok(guard) = self.controller.credentials().try_lock_owned() else {
      return Task::ready(Err("Wait for the current token change to finish.".into()));
    };
    let secrets = self.controller.secrets();
    let profile = id.clone();
    let rotate = matches!(action, TokenAction::Rotate);
    let work = self.controller.spawn_blocking(move || {
      let token = if rotate {
        EndpointToken::rotate(secrets.as_ref(), &profile)
      } else {
        EndpointToken::load_or_create(secrets.as_ref(), &profile)
      };
      (guard, profile, token)
    });
    cx.spawn(async move |this, cx| {
      let (_guard, id, result) = work.await.map_err(|_| "Could not access the token.")?;
      let token = result.map_err(|error| error.to_string())?;
      this
        .update(cx, |model, cx| {
          if model.applied.profile(&id).is_none() {
            return Err(EditError::ProfileMissing.to_string());
          }
          if model.token_errors.remove(&id) {
            cx.notify();
          }
          let text = match action {
            TokenAction::Copy => token.expose().to_owned(),
            TokenAction::Setup(harness) => harness.setup(&model.client_endpoint(), token.expose()),
            TokenAction::Rotate => return Ok(()),
          };
          cx.write_to_clipboard(ClipboardItem::new_string(text));
          Ok(())
        })
        .map_err(|_| "Settings closed.".to_owned())?
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn an_unspecified_bind_is_reached_on_loopback() {
    assert_eq!(reachable("0.0.0.0:3040".parse().unwrap()).to_string(), "127.0.0.1:3040");
    assert_eq!(reachable("[::]:3041".parse().unwrap()).to_string(), "[::1]:3041");
    let lan = "192.168.1.20:3040".parse().unwrap();
    assert_eq!(reachable(lan), lan);
  }
}
