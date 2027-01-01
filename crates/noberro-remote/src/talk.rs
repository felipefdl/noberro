//! `/v1/talk`: chat streams follow the shared transcript independently. Only voice streams compete for the
//! session's audio ([`crate::AudioSwitch`]) and leave it open for a resume window after a drop.

mod chat;

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::future::Either;
use futures_util::{StreamExt as _, stream};
use http::{Response, StatusCode, header};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Frame as BodyFrame, Incoming};
use noberro_session::prompts::display_name;
use noberro_session::{Phase, SessionEvent, Surface, ToolState};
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
  pub(super) retired: bool,
}

impl Hub {
  /// Invalidate late hellos and cancel any grace timer, including when this profile is selected again.
  pub(super) fn retire(&mut self) {
    self.retired = true;
    if let Some(holder) = self.holder.take() {
      holder.finish(EndReason::ProfileChanged);
    }
  }
}

struct Holder {
  device_id: String,
  stream: u64,
  /// Tells the holding stream it was replaced; `None` while its stream has dropped.
  kick: Option<oneshot::Sender<EndReason>>,
  /// The resume window running while the stream has dropped.
  window: Option<AbortHandle>,
}

impl Holder {
  /// Ends this holder's stream or window, for a stream that takes its place.
  fn finish(self, reason: EndReason) {
    if let Some(window) = self.window {
      window.abort();
    }
    if let Some(kick) = self.kick {
      let _ = kick.send(reason);
    }
  }
}

/// Answers `/v1/talk` at once and runs the stream behind it.
pub fn open(shared: Arc<Shared>, device: Device, body: Incoming) -> Response<Body> {
  let frames = stream::once(handshake(shared, device, body))
    .flatten()
    .map(|frame| Ok::<_, Infallible>(BodyFrame::data(frame)));
  let mut response = Response::new(BodyExt::boxed(StreamBody::new(frames)));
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

fn send(out: &Outbox, message: &ServerMessage<'_>) {
  let _ = out.send(crate::frame::message(message));
}

fn ended(out: &Outbox, reason: EndReason, message: Option<&str>) {
  send(
    out,
    &ServerMessage::Ended {
      reason,
      message: message.unwrap_or_default(),
    },
  );
}

/// Select the response queue after hello. Chat can wait for the reader without blocking voice or the session.
async fn handshake(shared: Arc<Shared>, device: Device, body: Incoming) -> impl futures_util::Stream<Item = Bytes> {
  let mut reader = Reader {
    body,
    decoder: Decoder::default(),
  };
  let start = hello(&mut reader).await;
  if let Ok((Start::Chat, surface)) = start {
    let (out, frames) = mpsc::channel(8);
    tokio::spawn(chat::serve(shared, device, surface, reader, out));
    return Either::Left(stream::unfold(frames, |mut frames| async move {
      Some((frames.recv().await?, frames))
    }));
  }
  let (out, frames) = mpsc::unbounded_channel();
  match start {
    Ok((start, surface)) => match shared.active.binding() {
      Err(EndReason::NoAssistant | EndReason::Unavailable) if matches!(start, Start::Button { .. }) => {
        ended(&out, EndReason::ButtonUnavailable, None);
      }
      Err(reason) => ended(&out, reason, None),
      Ok(route) => {
        let stream = Stream {
          id: shared.next_stream(),
          route,
          shared,
          device,
          out,
        };
        tracing::info!(device = %stream.device.id, "a paired device opened a voice stream");
        tokio::spawn(stream.talk(start, surface, reader));
      }
    },
    Err(Some(message)) => ended(&out, EndReason::Error, Some(&message)),
    Err(None) => {}
  }
  Either::Right(stream::unfold(frames, |mut frames| async move {
    Some((frames.recv().await?, frames))
  }))
}

async fn hello(reader: &mut Reader) -> Result<(Start, Surface), Option<String>> {
  match tokio::time::timeout(HELLO_WAIT, reader.next()).await {
    Ok(Ok(Frame::Message(DeviceMessage::Hello {
      protocol,
      start,
      surface,
    })))
      if protocol == PROTOCOL =>
    {
      Ok((start, surface))
    }
    Ok(Ok(Frame::Message(DeviceMessage::Hello { protocol, .. } | DeviceMessage::IncompatibleHello { protocol }))) => {
      Err(Some(version_mismatch(protocol)))
    }
    Ok(Ok(_)) => Err(Some("The first frame must be hello.".to_owned())),
    Ok(Err(ReadError::Frame(error))) => Err(Some(error.to_string())),
    Ok(Err(ReadError::Dropped)) => Err(None),
    Err(_) => Err(Some("No hello came in time.".to_owned())),
  }
}

fn interval(period: Duration) -> tokio::time::Interval {
  let mut interval = tokio::time::interval_at(Instant::now() + period, period);
  interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
  interval
}

/// How a stream left the conversation.
enum Exit {
  /// The device said `end`.
  HangUp,
  /// The stream dropped: the conversation waits for `resume`.
  Dropped,
  /// Another stream or profile took the conversation.
  Retired(EndReason),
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
  route: Arc<crate::listener::Binding>,
  device: Device,
  out: Outbox,
}

impl Stream {
  fn send(&self, message: &ServerMessage<'_>) {
    send(&self.out, message);
  }

  async fn talk(self, start: Start, surface: Surface, mut reader: Reader) {
    let starting = self.route.starting.lock().await;
    let mut metadata = self.route.info.subscribe();
    if let Start::Button { button } = &start
      && !metadata.borrow().buttons.iter().any(|item| &item.id == button)
    {
      return ended(&self.out, EndReason::ButtonUnavailable, None);
    }
    let mut events = self.route.conversation.events();
    let (kick, kicked) = oneshot::channel();
    let remote = if start == Start::Resume {
      let Some(remote) = self.resume(kick) else {
        tracing::info!(device = %self.device.id, "resume found no conversation to continue");
        return ended(&self.out, EndReason::Gone, None);
      };
      remote
    } else {
      let Some(remote) = self.take_over(kick) else {
        return ended(&self.out, EndReason::ProfileChanged, None);
      };
      remote
    };
    {
      let info = metadata.borrow_and_update();
      self.send(&ServerMessage::Ready {
        protocol: PROTOCOL,
        server: &self.shared.name,
        profile: (&*info).into(),
        buttons: &info.buttons,
      });
    }
    remote.bind(self.id, self.out.clone());
    let conversation = &self.route.conversation;
    let was_open = conversation.phase().is_active();
    if let Some(phase) = phase_name(&conversation.phase()) {
      self.send(&ServerMessage::Phase { phase });
    }
    match start {
      Start::Talk | Start::Resume => conversation.talk(surface).await,
      Start::Button { button } => {
        if !conversation.run_button(&button, surface).await {
          drop(starting);
          return self
            .leave(&remote, Exit::Ended(EndReason::ButtonUnavailable, None))
            .await;
        }
      }
      Start::Chat => {}
    }
    drop(starting);
    let exit = if let Some((reason, message)) = end_of(&conversation.phase()) {
      Exit::Ended(reason, message)
    } else {
      // Phases from before the conversation opened may still be queued: an inactive one counts only once an active
      // one came.
      tokio::select! {
        biased;
        reason = kicked => Exit::Retired(reason.unwrap_or(EndReason::Ended)),
        exit = self.serve(&remote, &mut reader, &mut events, was_open, &mut metadata) => exit,
      }
    };
    self.leave(&remote, exit).await;
  }

  /// Takes the conversation from whoever holds it and the audio for this device.
  fn take_over(&self, kick: oneshot::Sender<EndReason>) -> Option<Arc<RemoteDevice>> {
    let mut hub = lock(&self.route.hub);
    if hub.retired {
      return None;
    }
    let previous = hub.holder.replace(Holder {
      device_id: self.device.id.clone(),
      stream: self.id,
      kick: Some(kick),
      window: None,
    });
    // Hold the lease through attachment so a concurrent retirement detaches this exact call.
    let remote = self.route.switch.attach();
    drop(hub);
    if let Some(previous) = previous {
      previous.finish(EndReason::Replaced);
    }
    Some(remote)
  }

  /// Continues the conversation this device held when its stream dropped, if it is still open.
  fn resume(&self, kick: oneshot::Sender<EndReason>) -> Option<Arc<RemoteDevice>> {
    if !self.route.conversation.phase().is_active() {
      return None;
    }
    let remote = self.route.switch.remote()?;
    let mut hub = lock(&self.route.hub);
    if hub.retired {
      return None;
    }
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
    previous.finish(EndReason::Replaced);
    Some(remote)
  }

  /// Moves frames both ways until the stream leaves the conversation.
  async fn serve(
    &self,
    remote: &RemoteDevice,
    reader: &mut Reader,
    events: &mut broadcast::Receiver<SessionEvent>,
    was_open: bool,
    metadata: &mut tokio::sync::watch::Receiver<noberro_session::RouteInfo>,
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
    let mut ping = interval(PING_EVERY);
    let mut check = interval(PAIRED_CHECK);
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
          Ok(Frame::Message(DeviceMessage::Mute { muted })) => self.route.conversation.set_muted(muted).await,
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
          Ok(Frame::Message(_)) => {}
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
            if let Some(message) = message_for(&event) {
              self.send(&message);
            }
          }
          Err(broadcast::error::RecvError::Lagged(_)) => {}
          Err(broadcast::error::RecvError::Closed) => {
            ending = Some((EndReason::Error, Some("The session ended.".to_owned()), Instant::now()));
          }
        },
        Ok(()) = metadata.changed() => {
          let info = metadata.borrow_and_update();
          self.send(&ServerMessage::Route { profile: (&*info).into(), buttons: &info.buttons });
        },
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
    let switch = &self.route.switch;
    if lock(&self.route.hub).retired {
      remote.unbind(self.id);
      return ended(&self.out, EndReason::ProfileChanged, None);
    }
    match exit {
      Exit::Dropped => {
        tracing::info!(device = %self.device.id, "the stream dropped; the conversation waits for resume");
        self.wait_for_resume();
      }
      Exit::Retired(reason) => ended(&self.out, reason, None),
      Exit::Ended(reason, message) => {
        if self.release() {
          switch.detach();
        }
        ended(&self.out, reason, message.as_deref());
      }
      Exit::HangUp | Exit::Removed | Exit::Broken(_) => {
        // The device is done: nothing the end of the conversation plays or flushes goes to it.
        remote.unbind(self.id);
        if self.release() {
          self.route.conversation.stop().await;
          switch.detach();
        }
        let (reason, message) = match exit {
          Exit::HangUp => (EndReason::Hangup, None),
          Exit::Removed => (EndReason::Removed, None),
          Exit::Broken(message) => (EndReason::Error, Some(message)),
          _ => (EndReason::Ended, None),
        };
        tracing::info!(device = %self.device.id, ?reason, "the stream ended the conversation");
        ended(&self.out, reason, message.as_deref());
      }
    }
    remote.unbind(self.id);
  }

  /// Lets go of the conversation if this stream holds it; whether it did.
  fn release(&self) -> bool {
    let mut hub = lock(&self.route.hub);
    let ours = !hub.retired && hub.holder.as_ref().is_some_and(|holder| holder.stream == self.id);
    if ours {
      hub.holder = None;
    }
    drop(hub);
    ours
  }

  /// Keeps the conversation for this device through the resume window.
  fn wait_for_resume(&self) {
    let mut hub = lock(&self.route.hub);
    if hub.retired {
      return;
    }
    let Some(holder) = hub.holder.as_mut().filter(|holder| holder.stream == self.id) else {
      return;
    };
    holder.kick = None;
    let window = tokio::spawn(resume_window(self.route.clone(), self.id, self.shared.resume_window));
    holder.window = Some(window.abort_handle());
    drop(hub);
  }
}

/// Ends the dropped stream's conversation when no `resume` came within `window`, or forgets the stream once the
/// conversation ended at the computer meanwhile; either way the audio goes back to the computer.
async fn resume_window(shared: Arc<crate::listener::Binding>, stream: u64, window: Duration) {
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
fn message_for(event: &SessionEvent) -> Option<ServerMessage<'_>> {
  match event {
    SessionEvent::Transcript(line) => Some(ServerMessage::transcript(line)),
    SessionEvent::Tool { name, state } => {
      let active = match state {
        ToolState::Started { .. } | ToolState::Hosted => true,
        ToolState::Deferred { .. } | ToolState::Finished { .. } | ToolState::HostedDone => false,
      };
      Some(ServerMessage::Tool {
        name: tool_label(name),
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
