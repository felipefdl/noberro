use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use noberro_session::provider::{ProviderEvent, ProviderFactory, Record, SessionSetup, ToolUpdate, VoiceProvider};
use noberro_session::secrets::Secrets;
use noberro_session::tools::{SourceFactory, ToolSource};
use noberro_session::{Config, MemorySecrets, Phase, ResolvedProfile, Session, Surface};

use super::*;
use crate::frame::MESSAGE;

// MARK: The device on its own

/// Frames a device received, decoded: audio sample counts and message JSON.
#[derive(Debug, PartialEq)]
enum Got {
  Audio(usize),
  Message(String),
}

/// The frames sent so far; consecutive audio packets read as one count of samples, 480 a packet.
fn drain(out: &mut mpsc::UnboundedReceiver<Bytes>) -> Vec<Got> {
  let mut got = Vec::new();
  while let Ok(frame) = out.try_recv() {
    let payload = frame.slice(5..);
    if frame[0] == MESSAGE {
      got.push(Got::Message(String::from_utf8(payload.to_vec()).unwrap()));
    } else if let Some(Got::Audio(samples)) = got.last_mut() {
      *samples += 480;
    } else {
      got.push(Got::Audio(480));
    }
  }
  got
}

fn bound() -> (Arc<RemoteDevice>, mpsc::UnboundedReceiver<Bytes>) {
  let device = RemoteDevice::new();
  let (out, receiver) = mpsc::unbounded_channel();
  device.bind(1, out);
  (device, receiver)
}

fn playback(device: &RemoteDevice) -> (u64, u64) {
  let playback = AudioDevice::playback(device).unwrap();
  (playback.queued, playback.played)
}

#[test]
fn played_follows_the_reports_and_a_flush_counts_everything_as_played() {
  let (device, mut out) = bound();
  device.play(vec![1_000; 4_800]);
  assert_eq!(playback(&device), (4_800, 0));
  assert!(device.levels().output > 0.0, "the audio playing is metered");
  device.played(2_000);
  assert_eq!(playback(&device), (4_800, 2_000));
  device.flush();
  assert_eq!(
    playback(&device),
    (4_800, 4_800),
    "flushed audio counts as played at once"
  );
  assert!(device.all_played());
  assert!(device.levels().output < f32::EPSILON);
  device.play(vec![1_000; 480]);
  assert_eq!(playback(&device), (5_280, 4_800));
  // The device counts what it dropped as played, then plays the new audio.
  device.played(5_280);
  assert_eq!(playback(&device), (5_280, 5_280));
  assert_eq!(
    drain(&mut out),
    [
      Got::Audio(4_800),
      Got::Message(r#"{"type":"flush"}"#.to_owned()),
      Got::Audio(480)
    ]
  );
}

#[test]
fn without_a_stream_audio_is_discarded_and_a_new_stream_counts_from_its_start() {
  let (device, mut out) = bound();
  device.play(vec![1; 2_400]);
  device.unbind(1);
  assert_eq!(
    playback(&device),
    (2_400, 2_400),
    "unplayed audio of a dropped stream counts as played"
  );
  device.play(vec![1; 480]);
  assert_eq!(playback(&device), (2_880, 2_880));
  let (again, mut resumed) = mpsc::unbounded_channel();
  device.bind(2, again);
  device.play(vec![1; 960]);
  device.played(480);
  assert_eq!(playback(&device), (3_840, 3_360));
  assert_eq!(drain(&mut out), [Got::Audio(2_400)]);
  assert_eq!(drain(&mut resumed), [Got::Audio(960)]);
  device.unbind(1);
  assert_eq!(playback(&device), (3_840, 3_360), "an older stream unbinds nothing");
}

#[tokio::test(start_paused = true)]
async fn the_start_of_a_stretch_waits_for_the_playout_lead() {
  let (device, mut out) = bound();
  device.set_playout_lead(Duration::from_millis(200));
  device.play(vec![1; 2_400]);
  assert_eq!(drain(&mut out), [], "held back");
  assert_eq!(playback(&device), (2_400, 0));
  device.play(vec![1; 2_400]);
  assert_eq!(drain(&mut out), [Got::Audio(4_800)], "sent once the lead is queued");
  device.play(vec![1; 480]);
  assert_eq!(
    drain(&mut out),
    [Got::Audio(480)],
    "the rest of the stretch goes at once"
  );

  // A short stretch goes once the lead has passed.
  device.played(5_280);
  device.play(vec![1; 480]);
  assert_eq!(drain(&mut out), []);
  tokio::time::sleep(Duration::from_millis(250)).await;
  assert_eq!(drain(&mut out), [Got::Audio(480)]);
}

#[test]
fn the_microphone_arrives_in_chunks_unless_muted_and_mute_changes_are_told() {
  let (device, mut out) = bound();
  let config = AudioConfig {
    speech_gate: false,
    ..AudioConfig::default()
  };
  let (_, mut mic) = device.open(&config).unwrap();
  device.microphone(&[3_000; 1_000]);
  assert_eq!(mic.try_recv().unwrap().len(), CHUNK_SAMPLES);
  assert_eq!(mic.try_recv().unwrap().len(), CHUNK_SAMPLES);
  assert!(mic.try_recv().is_err());
  assert!(device.levels().input > 0.0);
  device.set_muted(true);
  device.microphone(&[3_000; 1_000]);
  assert!(mic.try_recv().is_err());
  assert!(device.levels().input < f32::EPSILON);
  assert_eq!(
    drain(&mut out),
    [Got::Message(r#"{"type":"muted","muted":true}"#.to_owned())]
  );
  device.close();
  assert!(matches!(mic.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)));
}

#[tokio::test(start_paused = true)]
async fn the_tail_of_a_stretch_goes_out_padded_and_counts_exactly() {
  let (device, mut out) = bound();
  device.play(vec![1_000; 300]);
  device.play(vec![1_000; 400]);
  assert_eq!(
    drain(&mut out),
    [Got::Audio(480)],
    "a whole packet at once; 220 samples wait"
  );
  assert_eq!(playback(&device), (700, 0));
  tokio::time::sleep(Duration::from_millis(100)).await;
  assert_eq!(
    drain(&mut out),
    [Got::Audio(480)],
    "the tail, padded, once no more audio came"
  );
  assert!(!device.all_played());
  device.played(960);
  assert_eq!(playback(&device), (700, 700), "the padding never counts");
  assert!(device.all_played());
}

#[tokio::test(start_paused = true)]
async fn a_flush_mid_stretch_drops_the_partial_packet_and_keeps_positions_exact() {
  let (device, mut out) = bound();
  device.play(vec![1_000; 700]);
  device.flush();
  assert_eq!(playback(&device), (700, 700));
  tokio::time::sleep(Duration::from_millis(100)).await;
  assert_eq!(
    drain(&mut out),
    [Got::Audio(480), Got::Message(r#"{"type":"flush"}"#.to_owned())],
    "the dropped tail never goes out"
  );
  device.play(vec![1_000; 480]);
  assert_eq!(drain(&mut out), [Got::Audio(480)]);
  device.played(480);
  assert_eq!(playback(&device), (1_180, 700));
  device.played(960);
  assert_eq!(playback(&device), (1_180, 1_180));
}

// MARK: The switch under a real session

/// The voice provider: ready at once, recording the microphone audio it gets.
#[derive(Default)]
struct FakeProviders {
  heard: Arc<Mutex<Vec<Pcm>>>,
  /// The session rested the connection (`disconnect`).
  rested: Arc<AtomicBool>,
}

impl ProviderFactory for FakeProviders {
  fn open(&self, _provider: &str, _setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    Ok(Arc::new(FakeVoice {
      heard: self.heard.clone(),
      rested: self.rested.clone(),
      events: Mutex::new(None),
    }))
  }
}

struct FakeVoice {
  heard: Arc<Mutex<Vec<Pcm>>>,
  rested: Arc<AtomicBool>,
  events: Mutex<Option<mpsc::UnboundedSender<ProviderEvent>>>,
}

impl VoiceProvider for FakeVoice {
  fn connect(&self) -> mpsc::UnboundedReceiver<ProviderEvent> {
    let (sender, receiver) = mpsc::unbounded_channel();
    let _ = sender.send(ProviderEvent::Ready);
    *lock(&self.events) = Some(sender);
    receiver
  }
  fn send_audio(&self, pcm: Pcm) {
    lock(&self.heard).push(pcm);
  }
  fn send_text(&self, _text: String) {}
  fn send_follow_up(&self, _text: String) {}
  fn send_context(&self, _text: String) {}
  fn send_history(&self, _record: Record) {}
  fn send_instructions(&self, _text: String) {}
  fn send_function_output(&self, _call_id: String, _output: String) {}
  fn update_tools(&self, _update: ToolUpdate) {}
  fn acknowledge_function(&self, _call_id: String, _output: String) {}
  fn disconnect(&self) {
    self.rested.store(true, Ordering::SeqCst);
  }
  fn close(&self) {}
}

struct NoSources;

impl SourceFactory for NoSources {
  fn build(&self, _config: &ResolvedProfile, _secrets: &dyn Secrets) -> Vec<Arc<dyn ToolSource>> {
    Vec::new()
  }
}

/// The computer's own audio: counts opens and tells whether the last one was dropped (closed).
#[derive(Default)]
struct Local {
  opens: AtomicUsize,
  closed: Arc<AtomicBool>,
  mic: Mutex<Option<mpsc::Sender<Pcm>>>,
  fail: AtomicBool,
}

struct LocalSpeaker {
  closed: Arc<AtomicBool>,
}

impl Drop for LocalSpeaker {
  fn drop(&mut self) {
    self.closed.store(true, Ordering::SeqCst);
  }
}

impl AudioDevice for LocalSpeaker {
  fn play(&self, _pcm: Pcm) {}
  fn flush(&self) {}
  fn set_muted(&self, _muted: bool) {}
  fn levels(&self) -> Levels {
    Levels::default()
  }
}

impl Local {
  fn opener(self: &Arc<Self>) -> AudioOpener {
    let local = self.clone();
    Arc::new(move |_config| {
      if local.fail.load(Ordering::SeqCst) {
        return Err("no microphone".to_owned());
      }
      local.opens.fetch_add(1, Ordering::SeqCst);
      local.closed.store(false, Ordering::SeqCst);
      let (sender, receiver) = mpsc::channel(16);
      *lock(&local.mic) = Some(sender);
      let device: Arc<dyn AudioDevice> = Arc::new(LocalSpeaker {
        closed: local.closed.clone(),
      });
      Ok((device, receiver))
    })
  }

  fn opens(&self) -> usize {
    self.opens.load(Ordering::SeqCst)
  }
}

struct Rig {
  session: Session,
  switch: AudioSwitch,
  local: Arc<Local>,
  providers: Arc<FakeProviders>,
}

fn rig(keep_ready: bool) -> Rig {
  rig_with(keep_ready, false)
}

fn rig_with(keep_ready: bool, speech_gate: bool) -> Rig {
  let file = Config::default();
  let mut config = file.resolve(&file.active().unwrap().id).unwrap();
  config.profile.herdr.previews = false;
  "xai".clone_into(&mut config.profile.provider);
  config.audio.keep_ready = keep_ready;
  config.audio.io.speech_gate = speech_gate;
  let local = Arc::new(Local::default());
  let switch = AudioSwitch::new(local.opener());
  let providers = Arc::new(FakeProviders::default());
  let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::with([("api-key/xai", "test-key")]));
  let session = Session::builder(config, secrets)
    .providers(providers.clone())
    .sources(Arc::new(NoSources))
    .audio_opener(switch.opener())
    .spawn();
  Rig {
    session,
    switch,
    local,
    providers,
  }
}

/// Waits up to 3 s for `condition`.
async fn eventually(what: &str, mut condition: impl FnMut() -> bool) {
  for _ in 0..300 {
    if condition() {
      return;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
  panic!("never: {what}");
}

impl Rig {
  async fn talk(&self) {
    self.session.talk(Surface::Computer).await;
    let mut phase = self.session.clone();
    while phase.phase() != Phase::Listening {
      tokio::time::timeout(Duration::from_secs(3), phase.phase_changed())
        .await
        .expect("listening in time");
    }
  }

  /// Attaches the device with a stream bound, as the listener does.
  fn attach(&self) -> (Arc<RemoteDevice>, mpsc::UnboundedReceiver<Bytes>) {
    let device = self.switch.attach();
    let (out, receiver) = mpsc::unbounded_channel();
    device.bind(1, out);
    (device, receiver)
  }

  /// The remote microphone reaches the provider.
  async fn hears_the_device(&self, device: &RemoteDevice) {
    lock(&self.providers.heard).clear();
    eventually("the provider hears the device", || {
      device.microphone(&[1_234; 480]);
      lock(&self.providers.heard)
        .iter()
        .any(|chunk| chunk.len() == CHUNK_SAMPLES && chunk[0] == 1_234)
    })
    .await;
  }
}

fn told_muted(out: &mut mpsc::UnboundedReceiver<Bytes>) -> bool {
  drain(out)
    .iter()
    .any(|got| matches!(got, Got::Message(json) if json.contains(r#""type":"muted""#)))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_attached_before_a_conversation_has_its_audio_from_the_start() {
  let rig = rig(false);
  let (device, mut out) = rig.attach();
  rig.talk().await;
  assert_eq!(rig.local.opens(), 0, "the computer's audio never opened");
  assert!(
    told_muted(&mut out),
    "the session told the device the microphone's state"
  );
  rig.hears_the_device(&device).await;

  rig.session.stop().await;
  rig.switch.detach();
  rig.talk().await;
  assert_eq!(
    rig.local.opens(),
    1,
    "after the device let go, the next conversation is local"
  );
  rig.session.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_attached_during_a_local_conversation_takes_its_audio() {
  let rig = rig(false);
  rig.talk().await;
  assert_eq!(rig.local.opens(), 1);
  let (device, mut out) = rig.attach();
  eventually("the computer's audio closes", || {
    rig.local.closed.load(Ordering::SeqCst)
  })
  .await;
  eventually("the session opens the device", || told_muted(&mut out)).await;
  assert!(rig.session.phase().is_active(), "the conversation goes on");
  rig.hears_the_device(&device).await;
  assert_eq!(rig.local.opens(), 1);

  // The device gives the audio back while the conversation is still open: the computer's audio opens again.
  rig.switch.detach();
  eventually("the computer's audio opens again", || rig.local.opens() == 2).await;
  rig.session.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_ready_audio_moves_to_the_device_and_back() {
  let rig = rig(true);
  eventually("keep_ready opens the computer's audio", || rig.local.opens() == 1).await;
  let (_device, mut out) = rig.attach();
  eventually("the computer's audio closes", || {
    rig.local.closed.load(Ordering::SeqCst)
  })
  .await;
  eventually("the idle session holds the device", || told_muted(&mut out)).await;
  rig.switch.detach();
  eventually("keep_ready opens the computer's audio again", || {
    rig.local.opens() == 2 && !rig.local.closed.load(Ordering::SeqCst)
  })
  .await;
  rig.session.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_device_a_failed_local_open_fails_the_conversation() {
  let rig = rig(false);
  rig.local.fail.store(true, Ordering::SeqCst);
  rig.session.talk(Surface::Computer).await;
  assert_eq!(
    rig.session.phase(),
    Phase::Error("Audio unavailable: no microphone".to_owned())
  );
  rig.session.shutdown().await;
}

/// Fan-like noise, loud and nothing like speech: what a phone's microphone sends in a quiet room is never exact zeros.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "clamped to the i16 range first"
)]
fn fan(samples: usize, seed: &mut u32, state: &mut f32) -> Vec<i16> {
  (0..samples)
    .map(|_| {
      *seed ^= *seed << 13;
      *seed ^= *seed >> 17;
      *seed ^= *seed << 5;
      let white = f32::from(u16::try_from(*seed % 2_000).unwrap()) / 1_000.0 - 1.0;
      *state = 0.95f32.mul_add(*state, 0.05 * white);
      (0.5 * *state * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16
    })
    .collect()
}

/// Feeds `seconds` of fan noise in 20 ms frames on paused time and, as a device does, reports its playback as it
/// goes: the start tone the conversation opens with plays out instead of keeping the conversation busy.
async fn quiet_room(device: &RemoteDevice, seconds: u32) {
  let (mut seed, mut state) = (0x9e37_79b9_u32, 0.0f32);
  let mut position = 0;
  for _ in 0..seconds * 50 {
    device.microphone(&fan(480, &mut seed, &mut state));
    tokio::time::sleep(Duration::from_millis(20)).await;
    position += 480;
    device.played(position);
  }
}

#[tokio::test(start_paused = true)]
async fn with_the_speech_gate_a_quiet_remote_conversation_rests() {
  let rig = rig_with(false, true);
  let (device, _out) = rig.attach();
  rig.talk().await;
  quiet_room(&device, 25).await;
  assert!(
    rig.providers.rested.load(Ordering::SeqCst),
    "the gate turned the room into silence"
  );
  rig.session.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn without_the_speech_gate_room_noise_keeps_the_connection_up() {
  let rig = rig_with(false, false);
  let (device, _out) = rig.attach();
  rig.talk().await;
  quiet_room(&device, 25).await;
  assert!(!rig.providers.rested.load(Ordering::SeqCst));
  rig.session.shutdown().await;
}
