//! Debug builds only: `NOBERRO_PANEL_DEMO=<scene>` plays made-up session events into the app, so the floating
//! panel can be looked at without a microphone or a provider. Scenes: `connecting`, `listening`, `thinking`,
//! `speaking`, `muted`, `resting` (the connection rests: nothing billed), `error`, `watching` (Watch on, no session),
//! `notifications` (idle timer alerts with no voice or provider), `cycle` (each panel in turn), and `conversation`
//! (turn after turn, in Portuguese and English, with long answers whose audio outlasts the turn). Every scene with
//! a conversation open reports made-up usage once a second; some start just before a number grows a digit (`9:59`,
//! `$9.99`, `59:59`, `999`), so the panel can be watched not moving when it does.

use std::time::Duration;

use noberro_session::audio::Levels;
use noberro_session::{AgentNotification, Phase, Role, SessionEvent, ToolState, TranscriptLine, Usage};
use tokio::runtime::Handle;
use tray_icon::menu::{MenuEvent, MenuId};

use crate::controller::{UiEvent, UiSender};

/// The environment variable that names the scene.
const SCENE_ENV: &str = "NOBERRO_PANEL_DEMO";
/// One level sample, as the session sends them.
const TICK: Duration = Duration::from_millis(50);
/// Level samples between usage reports: the session sends one a second.
const USAGE_TICKS: u32 = 20;
const QUESTION: &str = "How are my agents doing?";
const ANSWER: &str = "Three agents finished their work. The parser agent is still running its tests, and the docs \
                      agent is waiting for you to review a change.";

/// Starts the scene named in the environment, if any; `true` when one plays.
pub fn start(runtime: &Handle, ui: UiSender) -> bool {
  let Ok(scene) = std::env::var(SCENE_ENV) else {
    return false;
  };
  tracing::info!(scene, "panel demo");
  runtime.spawn(async move {
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut demo = Demo {
      ui,
      tick: 0,
      line: 10,
      opened: 0,
    };
    if scene == "notifications" {
      demo.notifications().await;
      return;
    }
    if scene == "conversation" {
      demo.conversation().await;
    }
    if scene == "cycle" {
      loop {
        for scene in [
          "connecting",
          "listening",
          "thinking",
          "speaking",
          "muted",
          "resting",
          "error",
          "watching",
        ] {
          demo.play(scene, 6).await;
        }
      }
    }
    loop {
      demo.play(&scene, 20).await;
    }
  });
  true
}

struct Demo {
  ui: UiSender,
  tick: u32,
  line: u64,
  /// Level samples since the `conversation` scene's conversation opened.
  opened: u32,
}

impl Demo {
  fn send(&self, event: SessionEvent) {
    let _ = self.ui.send(UiEvent::Session(event));
  }

  async fn notifications(&self) {
    for (id, agent, title, body) in [
      (
        1,
        "demo-studio",
        "Studio: Scheduled check",
        "All parser tests passed. The change is ready for review.",
      ),
      (
        2,
        "demo-docs",
        "Docs: Waiting for you",
        "The docs agent needs your approval for the new install steps.",
      ),
    ] {
      self.send(SessionEvent::AgentNotification(AgentNotification {
        id: u64::MAX - id,
        agent: Some(agent.to_owned()),
        title: title.to_owned(),
        body: body.to_owned(),
      }));
      tokio::time::sleep(Duration::from_secs(5)).await;
    }
  }

  fn transcript(&self, id: u64, role: Role, text: &str) {
    self.send(SessionEvent::Transcript(TranscriptLine {
      id,
      role,
      text: text.to_owned(),
      is_final: true,
    }));
  }

  /// A speech-like level: syllables over a slow phrase envelope.
  fn speech(&self) -> f32 {
    let t = f64::from(self.tick) * TICK.as_secs_f64();
    let phrase = (t * 0.9).sin().abs();
    let syllable = (t * 11.0).sin().mul_add(0.5, 0.5);
    narrow((phrase * syllable).mul_add(0.85, 0.08))
  }

  /// What `scene` has taken `seconds` into it, made up; none for a scene with no conversation open. Each starts
  /// somewhere else, a few just before a number grows a digit.
  fn usage(scene: &str, seconds: u32) -> Option<Usage> {
    let at = f64::from(seconds);
    // Start (seconds open), cost and its rate a second, context and its growth a second, limit, resting.
    let (start, cost, chars, window, resting) = match scene {
      "connecting" => (0, Some((0.0, 0.0)), (0, 0), Some(300_000), false),
      "listening" => (64, Some((0.12, 0.003)), (960, 8), None, false),
      "thinking" => (3_592, Some((2.4, 0.004)), (12_380, 30), Some(300_000), false),
      "speaking" => (595, Some((9.96, 0.01)), (298_900, 50), Some(300_000), false),
      "muted" => (125, None, (4_000, 0), None, false),
      "resting" => (420, Some((0.81, 0.0)), (22_000, 0), None, true),
      _ => return None,
    };
    Some(Usage {
      open: Duration::from_secs(u64::from(start + seconds)),
      connected: Duration::from_secs(u64::from(start + if resting { 0 } else { seconds })),
      cost_usd: cost.map(|(base, rate): (f64, f64)| rate.mul_add(at, base)),
      context_chars: Some(chars.0 + chars.1 * seconds),
      context_window: window,
      resting,
    })
  }

  /// Plays `scene` for about `seconds`.
  async fn play(&mut self, scene: &str, seconds: u32) {
    self.send(SessionEvent::Watch(scene == "watching"));
    let phase = match scene {
      "connecting" => Phase::Connecting,
      "listening" | "muted" | "resting" => Phase::Listening,
      "thinking" => Phase::Thinking,
      "speaking" => Phase::Speaking,
      "error" => Phase::Error(
        "The connection to xAI dropped and could not come back. Check the network and try again.".to_owned(),
      ),
      _ => Phase::Watching,
    };
    if matches!(scene, "connecting" | "watching") {
      self.send(SessionEvent::Phase(Phase::Idle));
    }
    // A session fails from an open panel; the panel does not open for an error alone.
    if scene == "error" {
      self.send(SessionEvent::Phase(Phase::Listening));
    }
    self.send(SessionEvent::Phase(phase));
    if scene == "muted" {
      let _ = self.ui.send(UiEvent::Menu(MenuEvent {
        id: MenuId::new("mute"),
      }));
    }
    if matches!(scene, "thinking" | "speaking") {
      self.transcript(1, Role::User, QUESTION);
    }
    if scene == "thinking" {
      self.send(SessionEvent::Tool {
        name: "check_agents".to_owned(),
        state: ToolState::Started {
          id: "demo".to_owned(),
          arguments: None,
        },
      });
    }
    let ticks = seconds * 20;
    let mut heard = 0_usize;
    if scene == "speaking" {
      self.line += 1;
      self.send(SessionEvent::Spoken {
        line: self.line,
        chars: 0,
      });
      self.transcript(self.line, Role::Assistant, ANSWER);
    }
    for tick in 0..ticks {
      if tick.is_multiple_of(USAGE_TICKS)
        && let Some(usage) = Self::usage(scene, tick / USAGE_TICKS)
      {
        self.send(SessionEvent::Usage(usage));
      }
      self.tick += 1;
      let level = self.speech();
      let (input, output) = match scene {
        "listening" => (level, 0.0),
        "speaking" => (0.0, level),
        _ => (0.0, 0.0),
      };
      self.send(SessionEvent::Levels(Levels {
        input,
        output,
        input_ungated: input,
      }));
      if scene == "speaking" && self.tick.is_multiple_of(4) {
        // About 14 characters a second, as speech goes; then the line starts over.
        heard = (heard + 3) % (ANSWER.len() + 20);
        self.send(SessionEvent::Spoken {
          line: self.line,
          chars: word_end(ANSWER, heard.min(ANSWER.len())),
        });
      }
      tokio::time::sleep(TICK).await;
    }
    if scene == "muted" {
      let _ = self.ui.send(UiEvent::Menu(MenuEvent {
        id: MenuId::new("mute"),
      }));
    }
  }
}

/// Turns of the `conversation` scene: what the person asks, and the answer.
const TURNS: [(&str, &str); 3] = [
  (
    "Como estão os meus agentes?",
    "Três agentes terminaram o trabalho. O agente do parser ainda está rodando os testes de integração, e o agente \
     da documentação espera a sua revisão de uma mudança no capítulo de instalação. Nenhum falhou desde a manhã, \
     então não há ação urgente; quando quiser, posso ler o resumo de cada um, começando pelo que está há mais tempo \
     parado, ou avisar assim que o parser terminar.",
  ),
  (
    "What is the parser agent doing right now?",
    "It is running the integration tests for the new block syntax. Forty of the sixty tests passed so far, and the \
     rest should take about two more minutes.",
  ),
  (
    "Avise quando ele terminar, por favor.",
    "Combinado. Vou avisar assim que o parser terminar, e também se algum teste falhar.",
  ),
];

/// What Show context shows while a demo plays: made up, in the shape the session writes (a title, a line of facts,
/// the instructions with their headings lowered, the conversation so far with a tool result fenced).
pub const CONTEXT: &str = "# What the model holds

xAI, demo-voice · open 7:42 · 12480 characters · connection connected

## Instructions

### Who you are

- You are a coworker who sits with the person at their computer and talks like a colleague.
- Keep answers short: one or two sentences unless asked for more.
- Never talk about your own bookkeeping.

### The agents

- Check on the agents without being asked when something changes.
- Name an agent by its project, never by its terminal id.
- Say when an agent waits for the person, and what it waits for.

### Speaking up

- When agent notifications are on, report when an agent finishes, fails, or needs the person.
- Do not repeat what the person already heard.

### Since this conversation opened

The person turned agent notifications on.

## The conversation so far

User: How are my agents doing?

Tool check_agents:

```
atlas    running   tests (40 of 60 passed)
lumen    done      docs for the install chapter
quill    blocked   waiting for review of a change
```

Assistant: Three agents finished their work. The parser agent is still running its tests, and the docs agent is \
waiting for you to review a change.

User: What is the parser agent doing right now?

Assistant: It is running the integration tests for the new block syntax. Forty of the sixty tests passed so far.

User: Tell me when it is done, please.

Tool turn_on_watch {}:

```
Agent notifications are on.
```

Assistant: Sure. I will tell you as soon as the parser agent finishes, and also if a test fails.

User: And the docs agent, what does it want me to look at?

Assistant: A change to the install chapter: it rewrote the steps for the command line tool and asks whether the \
new order reads right.

User: I will look after lunch.

Assistant: Fine. It will wait; nothing else depends on it.
";

impl Demo {
  /// Turn after turn forever, as a real session sends them: the person talks, the assistant thinks, then speaks;
  /// the provider ends the turn while the answer's audio still plays, and the voice fades only after it.
  async fn conversation(&mut self) -> ! {
    self.send(SessionEvent::Watch(false));
    self.send(SessionEvent::Phase(Phase::Idle));
    self.send(SessionEvent::Phase(Phase::Connecting));
    self.opened = 0;
    self.idle(20).await;
    let mut turn = 0_usize;
    loop {
      let Some((question, answer)) = TURNS.get(turn % TURNS.len()) else {
        continue;
      };
      turn += 1;
      self.send(SessionEvent::Phase(Phase::Listening));
      for _ in 0..60 {
        self.sample(self.speech(), 0.0).await;
      }
      self.line += 1;
      let request = self.line;
      let late = !turn.is_multiple_of(2);
      if !late {
        self.transcript(request, Role::User, question);
      }
      self.send(SessionEvent::Phase(Phase::Thinking));
      self.idle(25).await;
      self.line += 1;
      let line = self.line;
      self.send(SessionEvent::Phase(Phase::Speaking));
      self.send(SessionEvent::Spoken { line, chars: 0 });
      // The line as the provider streams it, leading space and all; the session counts its characters.
      self.transcript(line, Role::Assistant, &format!(" {answer}"));
      if late {
        self.transcript(request, Role::User, question);
      }
      let total = answer.chars().count() + 1;
      let (mut voiced, mut heard) = (0, 0);
      while heard < total {
        // About 15 characters a second, reported at word ends as the session does.
        voiced = (voiced + 3).min(total);
        heard = word_end(&format!(" {answer}"), voiced);
        if heard * 5 > total * 2 {
          // The provider is done long before the audio is: the turn ends, the voice goes on.
          self.send(SessionEvent::Phase(Phase::Listening));
        }
        self.send(SessionEvent::Spoken { line, chars: heard });
        for _ in 0..4 {
          self.sample(0.0, self.speech()).await;
        }
      }
      self.idle(30).await;
    }
  }

  /// One level sample, then the time until the next; once a second, what the conversation has taken.
  async fn sample(&mut self, input: f32, output: f32) {
    self.tick += 1;
    if self.opened.is_multiple_of(USAGE_TICKS) {
      let seconds = self.opened / USAGE_TICKS;
      self.send(SessionEvent::Usage(Usage {
        open: Duration::from_secs(u64::from(seconds)),
        connected: Duration::from_secs(u64::from(seconds)),
        cost_usd: Some(f64::from(seconds) * 0.002),
        context_chars: Some(900 + seconds * 25),
        context_window: Some(300_000),
        resting: false,
      }));
    }
    self.opened += 1;
    self.send(SessionEvent::Levels(Levels {
      input,
      output,
      input_ungated: input,
    }));
    tokio::time::sleep(TICK).await;
  }

  /// Silence for `ticks` samples.
  async fn idle(&mut self, ticks: u32) {
    for _ in 0..ticks {
      self.sample(0.0, 0.0).await;
    }
  }
}

/// `at` (characters) moved forward to the end of the word it falls in, as the session reports heard text.
fn word_end(text: &str, at: usize) -> usize {
  if at == 0 {
    return 0;
  }
  at + text.chars().skip(at).take_while(|c| !c.is_whitespace()).count()
}

#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "a level in 0..=1"
)]
const fn narrow(value: f64) -> f32 {
  value as f32
}
