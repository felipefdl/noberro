//! A chat stream owns neither the voice connection nor the turn it submits. Updates come from snapshots,
//! not the voice event queue: a slow device can skip intermediate words without losing completed lines.

use std::sync::Arc;

use bytes::Bytes;
use noberro_session::{CHAT_LINES, ChatState, Surface, TranscriptLine};
use tokio::sync::{mpsc, watch};

use super::{PAIRED_CHECK, PING_EVERY, ReadError, Reader, interval};
use crate::frame::{DeviceMessage, EndReason, Frame, ServerMessage, message};
use crate::listener::{Binding, Shared};
use crate::offer::PROTOCOL;
use crate::store::Device;

type SendResult<T = ()> = Result<T, mpsc::error::SendError<Bytes>>;

struct Chat {
  shared: Arc<Shared>,
  device: Device,
  surface: Surface,
  out: mpsc::Sender<Bytes>,
}

pub(super) async fn serve(
  shared: Arc<Shared>,
  device: Device,
  surface: Surface,
  reader: Reader,
  out: mpsc::Sender<Bytes>,
) {
  let chat = Chat {
    shared,
    device,
    surface,
    out,
  };
  let mut check = interval(PAIRED_CHECK);
  let mut active = chat.shared.active.subscribe();
  let route = match chat.shared.active.binding() {
    Ok(route) => route,
    Err(reason) => {
      let _ = chat.send(ServerMessage::Ended { reason, message: "" }).await;
      return;
    }
  };
  let run = chat.run(reader, &route);
  tokio::pin!(run);
  loop {
    tokio::select! {
      biased;
      _ = active.changed() => {
        let _ = chat.send(ServerMessage::Ended { reason: EndReason::ProfileChanged, message: "" }).await;
        return;
      }
      _ = &mut run => return,
      () = chat.out.closed() => return,
      _ = check.tick() => {
        // Removal must also interrupt a snapshot blocked on a slow reader.
        if let Some(end) = chat.pairing_failure() {
          let _ = chat.out.try_send(message(&end));
          return;
        }
      }
    }
  }
}

impl Chat {
  fn pairing_failure(&self) -> Option<ServerMessage<'static>> {
    match self.shared.store.devices() {
      Ok(devices)
        if devices
          .iter()
          .any(|device| device.certificate_sha256 == self.device.certificate_sha256) =>
      {
        None
      }
      Ok(_) => Some(ServerMessage::Ended {
        reason: EndReason::Removed,
        message: "",
      }),
      Err(error) => {
        tracing::warn!(%error, "could not read the paired devices");
        Some(ServerMessage::Ended {
          reason: EndReason::Error,
          message: "The computer could not check this device's pairing.",
        })
      }
    }
  }

  async fn send(&self, frame: ServerMessage<'_>) -> SendResult {
    self.out.send(message(&frame)).await
  }

  async fn run(&self, mut reader: Reader, route: &Binding) -> SendResult {
    // A device can be removed between the HTTP headers and hello.
    if let Some(end) = self.pairing_failure() {
      return self.send(end).await;
    }
    let mut metadata = route.info.subscribe();
    let mut info = metadata.borrow_and_update().clone();
    let mut state = route.conversation.chat_state();
    self
      .send(ServerMessage::Ready {
        protocol: PROTOCOL,
        server: &self.shared.name,
        profile: (&info).into(),
        buttons: &info.buttons,
      })
      .await?;
    let mut previous = self.publish(&info, &mut state, None).await?;
    let mut ping = interval(PING_EVERY);
    loop {
      tokio::select! {
        biased;
        Ok(()) = metadata.changed() => {
          info.clone_from(&metadata.borrow_and_update());
          self.send(ServerMessage::Route { profile: (&info).into(), buttons: &info.buttons }).await?;
        }
        _ = ping.tick() => self.send(ServerMessage::Ping).await?,
        changed = state.changed() => {
          if changed.is_err() {
            return self.send(ServerMessage::Ended { reason: EndReason::Ended, message: "" }).await;
          }
          previous = self.publish(&info, &mut state, Some(&previous)).await?;
        }
        frame = reader.next() => match frame {
          Ok(Frame::Message(DeviceMessage::Text { text })) => {
            if let Some(end) = self.pairing_failure() {
              return self.send(end).await;
            }
            match route.conversation.chat(text, self.surface).await {
              Ok(()) => self.send(ServerMessage::Accepted).await?,
              Err(message) => self.send(ServerMessage::Rejected { message: &message }).await?,
            }
          }
          Ok(Frame::Message(DeviceMessage::Reset)) => {
            if let Some(end) = self.pairing_failure() {
              return self.send(end).await;
            }
            route.conversation.reset_context().await;
            previous = self.publish(&info, &mut state, None).await?;
          }
          Ok(Frame::Message(DeviceMessage::End)) => {
            return self.send(ServerMessage::Ended { reason: EndReason::Hangup, message: "" }).await;
          }
          Ok(_) => {}
          Err(ReadError::Dropped) => return Ok(()),
          Err(ReadError::Frame(error)) => {
            return self.send(ServerMessage::Ended { reason: EndReason::Error, message: &error.to_string() }).await;
          }
        },
      }
    }
  }

  async fn publish(
    &self,
    info: &noberro_session::RouteInfo,
    state: &mut watch::Receiver<ChatState>,
    previous: Option<&ChatState>,
  ) -> SendResult<ChatState> {
    // Mark only this snapshot seen. Never hold the watch lock while waiting for network capacity.
    let current = state.borrow_and_update().clone();
    let retained = previous.and_then(|old| overlap(&old.lines, &current.lines));
    if retained.is_none() {
      self.send(ServerMessage::Clear { profile: info.into() }).await?;
    }
    for (index, line) in current.lines.iter().enumerate() {
      if retained
        .and_then(|lines| lines.get(index))
        .is_none_or(|old| !Arc::ptr_eq(old, line))
      {
        self.send(ServerMessage::transcript(line)).await?;
      }
    }
    if retained.is_none() || previous.is_none_or(|old| old.busy != current.busy || old.error != current.error) {
      self
        .send(ServerMessage::ChatState {
          busy: current.busy,
          error: current.error.as_deref().unwrap_or_default(),
        })
        .await?;
    }
    Ok(current)
  }
}

/// The old suffix still present at the start of the new window. No overlap means a reset (possibly followed
/// by more turns before we woke up) or an entire window of missed lines. Either needs a replacement snapshot.
fn overlap<'a>(old: &'a [Arc<TranscriptLine>], new: &[Arc<TranscriptLine>]) -> Option<&'a [Arc<TranscriptLine>]> {
  if old.is_empty() {
    return Some(old);
  }
  let first = new.first()?.id;
  let start = old.iter().position(|line| line.id == first)?;
  if start > 0 && new.len() < CHAT_LINES {
    return None;
  }
  let retained = old.get(start..)?;
  (retained.len() <= new.len() && retained.iter().zip(new).all(|(a, b)| a.id == b.id)).then_some(retained)
}
