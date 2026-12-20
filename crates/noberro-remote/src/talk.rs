//! `/v1/talk`: one HTTP/2 stream per device in the conversation, by the contract's conversation rules. One device
//! holds the conversation at a time; while it does, the session's audio is that device's ([`crate::AudioSwitch`]). A stream
//! that drops without `end` leaves the conversation open for the resume window; `end`, the end of the conversation
//! at the computer, removal of the device, or the window running out ends it.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream;
use http::{Response, StatusCode, header};
use http_body_util::{BodyExt as _, StreamBody};
use hyper::body::{Frame as BodyFrame, Incoming};
use noberro_session::prompts::display_name;
use noberro_session::{Phase, Role, SessionEvent, ToolState};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, MissedTickBehavior};

use crate::codec::Uplink;
use crate::frame::{Decoder, DeviceMessage, EndReason, Frame, FrameError, ServerMessage, Start};
use crate::listener::{Body, Shared};
use crate::offer::PROTOCOL;
use crate::store::Device;
use crate::switch::{Outbox, RemoteDevice, lock};

/// How long a new stream may take to send `hello`.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// How often the computer pings a stream.
const PING_EVERY: Duration = Duration::from_secs(5);
/// How often a stream checks that its device is still paired.
const PAIRED_CHECK: Duration = Duration::from_secs(1);
/// How long an end at the computer waits for the device to report the audio sent as played.
const PLAYED_WAIT: Duration = Duration::from_secs(10);

/// Who holds the conversation.
#[derive(Default)]
pub struct Hub {
  holder: Option<Holder>,
}

struct Holder {
  device_id: String,
  stream: u64,
  /// Tells the holding stream it was replaced; `None` while its stream has dropped.
  kick: Option<oneshot::Sender<()>>,
  /// The resume window running while the stream has dropped.
  window: Option<AbortHandle>,
}

impl Holder {
  /// Ends this holder's stream or window, for a stream that takes its place.
  fn replace(self) {
    if let Some(window) = self.window {
      window.abort();
    }
    if let Some(kick) = self.kick {
      let _ = kick.send(());
    }
  }
}

/// Answers `/v1/talk` at once and runs the stream behind it.
pub fn open(shared: Arc<Shared>, device: Device, body: Incoming) -> Response<Body> {
  let (out, frames) = mpsc::unbounded_channel::<Bytes>();
  tokio::spawn(run(shared, device, body, out));
  let frames = stream::unfold(frames, |mut frames| async move {
    let frame = frames.recv().await?;
    Some((Ok::<_, Infallible>(BodyFrame::data(frame)), frames))
  });
  let mut response = Response::new(StreamBody::new(frames).boxed());
  *response.status_mut() = StatusCode::OK;
  response.headers_mut().insert(
    header::CONTENT_TYPE,
    http::HeaderValue::from_static("application/octet-stream"),
  );
  response
}

/// Frames from the device.
struct Reader {
  body: Incoming,
  decoder: Decoder,
}

enum ReadError {
  /// The stream went away without `end`, or ended its body.
  Dropped,
  /// It sent something unreadable.
  Frame(FrameError),
}

impl Reader {
  /// The next frame. Cancel-safe: bytes read stay in the decoder.
  async fn next(&mut self) -> Result<Frame, ReadError> {
    loop {
      if let Some(frame) = self.decoder.next_frame().map_err(ReadError::Frame)? {
        return Ok(frame);
      }
      match self.body.frame().await {
        Some(Ok(frame)) => {
          if let Ok(data) = frame.into_data() {
            self.decoder.push(&data);
          }
        }
        Some(Err(_)) | None => return Err(ReadError::Dropped),
      }
    }
  }
}

fn send(out: &Outbox, message: &ServerMessage) {
  let _ = out.send(crate::frame::message(message));
}

fn ended(out: &Outbox, reason: EndReason, message: Option<String>) {
  send(out, &ServerMessage::Ended { reason, message });
}

async fn run(shared: Arc<Shared>, device: Device, body: Incoming, out: Outbox) {
  let mut reader = Reader {
    body,
    decoder: Decoder::default(),
  };
  let start = match tokio::time::timeout(HELLO_WAIT, reader.next()).await {
    Ok(Ok(Frame::Message(DeviceMessage::Hello { protocol, start }))) if protocol == PROTOCOL => start,
    Ok(Ok(Frame::Message(DeviceMessage::Hello { protocol, .. }))) => {
      return ended(&out, EndReason::Error, Some(version_mismatch(protocol)));
    }
    Ok(Ok(_)) => {
      return ended(
        &out,
        EndReason::Error,
        Some("The first frame must be hello.".to_owned()),
      );
    }
    Ok(Err(ReadError::Frame(error))) => return ended(&out, EndReason::Error, Some(error.to_string())),
    Ok(Err(ReadError::Dropped)) => return,
    Err(_) => return ended(&out, EndReason::Error, Some("No hello came in time.".to_owned())),
  };
  let stream = Stream {
    id: shared.next_stream(),
    shared,
    device,
    out,
  };
  tracing::info!(device = %stream.device.id, ?start, "a paired device opened a stream");
  stream.talk(start, reader).await;
}

/// How a stream left the conversation.
enum Exit {
  /// The device said `end`.
  HangUp,
  /// The stream dropped: the conversation waits for `resume`.
  Dropped,
  /// Another stream took the conversation.
  Replaced,
  /// The device was unpaired.
  Removed,
  /// The device sent an unreadable frame.
  Broken(String),
  /// The conversation ended at the computer; the device has played what was sent (or the wait ran out).
  Ended(EndReason, Option<String>),
}

struct Stream {
  id: u64,
  shared: Arc<Shared>,
  device: Device,
  out: Outbox,
}

impl Stream {
  fn send(&self, message: &ServerMessage) {
    send(&self.out, message);
  }

  async fn talk(self, start: Start, mut reader: Reader) {
    let mut events = self.shared.conversation.events();
    let (kick, mut kicked) = oneshot::channel();
    let remote = if start == Start::Resume {
      let Some(remote) = self.resume(kick) else {
        tracing::info!(device = %self.device.id, "resume found no conversation to continue");
        return ended(&self.out, EndReason::Gone, None);
      };
      remote
    } else {
      self.take_over(kick)
    };
    self.send(&ServerMessage::Ready {
      protocol: PROTOCOL,
      server: self.shared.name.clone(),
    });
    remote.bind(self.id, self.out.clone());
    let conversation = &self.shared.conversation;
    let was_open = conversation.phase().is_active();
    if let Some(phase) = phase_name(&conversation.phase()) {
      self.send(&ServerMessage::Phase { phase });
    }
    match start {
      Start::Talk => conversation.talk().await,
      Start::Brief => conversation.brief().await,
      Start::Resume => {}
    }
    let exit = match end_of(&conversation.phase()) {
      Some((reason, message)) => Exit::Ended(reason, message),
      // Phases from before the conversation opened may still be queued: an inactive one counts only once an active
      // one came.
      None => {
        self
          .serve(&remote, &mut reader, &mut events, &mut kicked, was_open)
          .await
      }
    };
    self.leave(&remote, exit).await;
  }

  /// Takes the conversation from whoever holds it and the audio for this device.
  fn take_over(&self, kick: oneshot::Sender<()>) -> Arc<RemoteDevice> {
    let previous = lock(&self.shared.hub).holder.replace(Holder {
      device_id: self.device.id.clone(),
      stream: self.id,
      kick: Some(kick),
      window: None,
    });
    if let Some(previous) = previous {
      previous.replace();
    }
    self.shared.switch.attach()
  }

  /// Continues the conversation this device held when its stream dropped, if it is still open.
  fn resume(&self, kick: oneshot::Sender<()>) -> Option<Arc<RemoteDevice>> {
    if !self.shared.conversation.phase().is_active() {
      return None;
    }
    let remote = self.shared.switch.remote()?;
    let mut hub = lock(&self.shared.hub);
    let holder = hub
      .holder
      .as_mut()
      .filter(|holder| holder.device_id == self.device.id)?;
    let previous = std::mem::replace(
      holder,
      Holder {
        device_id: self.device.id.clone(),
        stream: self.id,
        kick: Some(kick),
        window: None,
      },
    );
    drop(hub);
    previous.replace();
    Some(remote)
  }

  /// Moves frames both ways until the stream leaves the conversation.
  async fn serve(
    &self,
    remote: &RemoteDevice,
    reader: &mut Reader,
    events: &mut broadcast::Receiver<SessionEvent>,
    kicked: &mut oneshot::Receiver<()>,
    was_open: bool,
  ) -> Exit {
    let mut opened = was_open;
    let mut uplink = match Uplink::new() {
      Ok(uplink) => Some(uplink),
      Err(error) => {
        tracing::error!(%error, "no Opus decoder: the device's microphone is not heard");
        None
      }
    };
    let mut ending: Option<(EndReason, Option<String>, Instant)> = None;
    let mut ping = tokio::time::interval_at(Instant::now() + PING_EVERY, PING_EVERY);
    let mut check = tokio::time::interval_at(Instant::now() + PAIRED_CHECK, PAIRED_CHECK);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    check.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
      if let Some((reason, message, deadline)) = &ending
        && (remote.all_played() || Instant::now() >= *deadline)
      {
        return Exit::Ended(*reason, message.clone());
      }
      tokio::select! {
        frame = reader.next() => match frame {
          Ok(Frame::Audio(packet)) => match uplink.as_mut().map(|uplink| uplink.decode(&packet)) {
            Some(Ok(samples)) => remote.microphone(samples),
            Some(Err(error)) => tracing::debug!(%error, bytes = packet.len(), "an audio packet was dropped"),
            None => {}
          },
          Ok(Frame::Message(DeviceMessage::Mute { muted })) => self.shared.conversation.set_muted(muted).await,
          Ok(Frame::Message(DeviceMessage::Played { position })) => remote.played(position),
          Ok(Frame::Message(DeviceMessage::End)) => return Exit::HangUp,
          Ok(Frame::Message(DeviceMessage::AudioSetup(setup))) => tracing::info!(
            device = %self.device.id,
            route = ?setup.route,
            hardware_rate = setup.hardware_rate,
            output_rate = setup.output_rate,
            input = ?setup.input,
            "device audio"
          ),
          Ok(Frame::Message(DeviceMessage::Hello { .. } | DeviceMessage::Unknown)) => {}
          Err(ReadError::Dropped) => return Exit::Dropped,
          Err(ReadError::Frame(error)) => return Exit::Broken(error.to_string()),
        },
        event = events.recv(), if ending.is_none() => match event {
          Ok(SessionEvent::Phase(phase)) => match end_of(&phase) {
            Some((reason, message)) if opened => ending = Some((reason, message, Instant::now() + PLAYED_WAIT)),
            Some(_) => {}
            None => {
              opened = true;
              if let Some(phase) = phase_name(&phase) {
                self.send(&ServerMessage::Phase { phase });
              }
            }
          },
          Ok(event) => {
            if let Some(message) = message_for(event) {
              self.send(&message);
            }
          }
          Err(broadcast::error::RecvError::Lagged(_)) => {}
          Err(broadcast::error::RecvError::Closed) => {
            ending = Some((EndReason::Error, Some("The session ended.".to_owned()), Instant::now()));
          }
        },
        _ = &mut *kicked => return Exit::Replaced,
        _ = ping.tick() => self.send(&ServerMessage::Ping),
        _ = check.tick() => match self.shared.store.devices() {
          Ok(devices) if !devices.iter().any(|device| device.id == self.device.id) => return Exit::Removed,
          Ok(_) => {}
          Err(error) => tracing::warn!(%error, "could not read the paired devices"),
        },
      }
    }
  }

  /// Does what `exit` means for the conversation and the audio, and closes the stream.
  async fn leave(&self, remote: &RemoteDevice, exit: Exit) {
    let switch = &self.shared.switch;
    match exit {
      Exit::Dropped => {
        tracing::info!(device = %self.device.id, "the stream dropped; the conversation waits for resume");
        self.wait_for_resume();
      }
      Exit::Replaced => {
        tracing::info!(device = %self.device.id, "another stream took the conversation");
        ended(&self.out, EndReason::Replaced, None);
      }
      Exit::Ended(reason, message) => {
        if self.release() {
          switch.detach();
        }
        ended(&self.out, reason, message);
      }
      Exit::HangUp | Exit::Removed | Exit::Broken(_) => {
        // The device is done: nothing the end of the conversation plays or flushes goes to it.
        remote.unbind(self.id);
        if self.release() {
          self.shared.conversation.stop().await;
          switch.detach();
        }
        let (reason, message) = match exit {
          Exit::HangUp => (EndReason::Hangup, None),
          Exit::Removed => (EndReason::Removed, None),
          Exit::Broken(message) => (EndReason::Error, Some(message)),
          _ => (EndReason::Ended, None),
        };
        tracing::info!(device = %self.device.id, ?reason, "the stream ended the conversation");
        ended(&self.out, reason, message);
      }
    }
    remote.unbind(self.id);
  }

  /// Lets go of the conversation if this stream holds it; whether it did.
  fn release(&self) -> bool {
    let mut hub = lock(&self.shared.hub);
    let ours = hub.holder.as_ref().is_some_and(|holder| holder.stream == self.id);
    if ours {
      hub.holder = None;
    }
    drop(hub);
    ours
  }

  /// Keeps the conversation for this device through the resume window.
  fn wait_for_resume(&self) {
    let mut hub = lock(&self.shared.hub);
    let Some(holder) = hub.holder.as_mut().filter(|holder| holder.stream == self.id) else {
      return;
    };
    holder.kick = None;
    let window = tokio::spawn(resume_window(self.shared.clone(), self.id, self.shared.resume_window));
    holder.window = Some(window.abort_handle());
    drop(hub);
  }
}

/// Ends the dropped stream's conversation when no `resume` came within `window`, or forgets the stream once the
/// conversation ended at the computer meanwhile; either way the audio goes back to the computer.
async fn resume_window(shared: Arc<Shared>, stream: u64, window: Duration) {
  let mut events = shared.conversation.events();
  let deadline = tokio::time::sleep(window);
  tokio::pin!(deadline);
  if shared.conversation.phase().is_active() {
    loop {
      tokio::select! {
        () = &mut deadline => break,
        event = events.recv() => match event {
          Ok(SessionEvent::Phase(phase)) if !phase.is_active() => break,
          Err(broadcast::error::RecvError::Closed) => break,
          _ => {}
        },
      }
    }
  }
  let held = {
    let mut hub = lock(&shared.hub);
    let ours = hub
      .holder
      .as_ref()
      .is_some_and(|holder| holder.stream == stream && holder.kick.is_none());
    if ours {
      hub.holder = None;
    }
    ours
  };
  if held {
    tracing::info!("no resume came; the conversation ends");
    shared.conversation.stop().await;
    shared.switch.detach();
  }
}

/// Why a `hello` of another protocol version is refused, for the person holding the device.
fn version_mismatch(protocol: u32) -> String {
  if protocol < PROTOCOL {
    "The Noberro app on this device is out of date. Update it to talk through this computer.".to_owned()
  } else {
    "Noberro on this computer is older than the app on this device. Update Noberro on the computer.".to_owned()
  }
}

/// The wire name of an active phase.
const fn phase_name(phase: &Phase) -> Option<&'static str> {
  match phase {
    Phase::Connecting => Some("connecting"),
    Phase::Reconnecting => Some("reconnecting"),
    Phase::Listening => Some("listening"),
    Phase::Thinking => Some("thinking"),
    Phase::Speaking => Some("speaking"),
    Phase::Idle | Phase::Watching | Phase::Error(_) => None,
  }
}

/// How the stream ends when the session is in `phase`: `None` while a conversation is open.
fn end_of(phase: &Phase) -> Option<(EndReason, Option<String>)> {
  match phase {
    Phase::Error(message) => Some((EndReason::Error, Some(message.clone()))),
    Phase::Idle | Phase::Watching => Some((EndReason::Ended, None)),
    _ => None,
  }
}

/// The message a session event becomes, if any.
fn message_for(event: SessionEvent) -> Option<ServerMessage> {
  match event {
    SessionEvent::Transcript(line) => Some(ServerMessage::Transcript {
      id: line.id,
      role: match line.role {
        Role::User => "user",
        Role::Assistant => "assistant",
      },
      text: line.text,
      is_final: line.is_final,
    }),
    SessionEvent::Tool { name, state } => {
      let active = match state {
        ToolState::Started { .. } | ToolState::Hosted => true,
        ToolState::Deferred { .. } | ToolState::Finished { .. } | ToolState::HostedDone => false,
      };
      Some(ServerMessage::Tool {
        name: tool_label(&name),
        active,
      })
    }
    SessionEvent::Notice(text) => Some(ServerMessage::Notice { text }),
    _ => None,
  }
}

/// A tool's function name as a person reads it: `check_agents` is "Check agents".
fn tool_label(name: &str) -> String {
  let name = display_name(name);
  let mut chars = name.chars();
  chars
    .next()
    .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn tool_names_read_as_labels() {
    assert_eq!(tool_label("check_agents"), "Check agents");
    assert_eq!(tool_label("home__lights_on"), "Home · lights on");
  }
}
