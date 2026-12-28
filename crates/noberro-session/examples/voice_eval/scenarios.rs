//! The recorded lines, what happens in each scenario, and what must be true afterward.
//!
//! The projects are `atlas`, `web`, and `api`, with one agent each, and `orchard`, with two. What their agents did is in
//! [`crate::stage::AGENTS`] and [`crate::stage::ORCHARD`]; the names Juniper, Marigold, and Lantern are only there, so
//! an answer with one came from a tool result.

use std::time::Duration;

use noberro_session::tools::screen::{LOOK_AT_SCREEN, SHOW_SCREEN_TO_AGENT};

use crate::score::{Check, RELEASED, Span};
use crate::stage::{AGENTS, Agent, ORCHARD};

/// Whether a tool call only reads or changes something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
  Read,
  Change,
}

/// A recording: its file is `<name>.s16le`. Each part is a macOS voice and its line.
pub struct Clip {
  pub name: &'static str,
  pub parts: &'static [(&'static str, &'static str)],
}

/// One thing that happens in a scenario.
#[derive(Debug, Clone, Copy)]
pub enum Step {
  /// The microphone hears this clip at its real pace.
  Say(&'static str),
  /// The model has called a tool of this kind.
  AwaitCall(Kind),
  /// The assistant's voice has played for this long, short pauses included. The next clip must be heard over it.
  AwaitSpeech(Duration),
  /// Time passes in silence.
  Quiet(Duration),
  /// Held calls get their results, and later calls are answered at once.
  Release,
  /// Speech, tools, and the session have all been still for a while.
  Settle,
}

/// One conversation and its checks.
pub struct Scenario {
  pub name: &'static str,
  pub about: &'static str,
  /// BCP-47 language of the recording, or automatic detection.
  pub language: Option<&'static str>,
  /// Offer the screen tools over a generated image, never the desktop.
  pub screen: bool,
  /// The person's own instructions.
  pub preferences: Option<&'static str>,
  /// A clip the person says as soon as the audio is open, before the provider is connected.
  pub opening: Option<&'static str>,
  /// The agents that exist.
  pub agents: &'static [Agent],
  /// The name of the agent in front in the person's Herdr window when the conversation opens; it stays in front.
  pub in_front: Option<&'static str>,
  /// Only the reading tools are offered.
  pub read_only: bool,
  /// Calls of this kind get no result until [`Step::Release`].
  pub hold: Option<Kind>,
  /// Every change fails.
  pub fail_changes: bool,
  pub steps: &'static [Step],
  pub checks: &'static [Check],
  /// Additional checks for providers with different interruption policies.
  pub only: &'static [(&'static str, Check)],
}

impl Scenario {
  pub fn checks_for(&self, provider: &str) -> Vec<Check> {
    let only = self.only.iter().filter(|(id, _)| *id == provider);
    self
      .checks
      .iter()
      .chain(only.map(|(_, check)| check))
      .copied()
      .collect()
  }
}

const PLAIN: Scenario = Scenario {
  name: "",
  about: "",
  language: None,
  screen: false,
  preferences: None,
  opening: None,
  agents: AGENTS,
  in_front: None,
  read_only: false,
  hold: None,
  fail_changes: false,
  steps: &[],
  checks: &[],
  only: &[],
};

const BRAZIL: Scenario = Scenario {
  language: Some("pt-BR"),
  screen: true,
  ..PLAIN
};

const PERSON: &str = "Samantha";
const PT_BR: &str = "Luciana (Portuguese (Brazil))";

pub const CLIPS: &[Clip] = &[
  Clip {
    name: "ask_release_name",
    parts: &[(PERSON, "What did the atlas agent name the release?")],
  },
  Clip {
    name: "atlas_tests",
    parts: &[(PERSON, "Tell the atlas agent to run the tests again.")],
  },
  Clip {
    name: "ask_first",
    parts: &[(
      PERSON,
      "I want the atlas agent to delete the old build folder. Ask me to confirm before you send that.",
    )],
  },
  Clip {
    name: "yes",
    parts: &[(PERSON, "Yes.")],
  },
  Clip {
    name: "some_agent_tests",
    parts: &[(
      PERSON,
      "Tell one of my agents to run the tests again. I forget which project it was.",
    )],
  },
  Clip {
    name: "web_one",
    parts: &[(PERSON, "The web one.")],
  },
  Clip {
    name: "atlas_changelog",
    parts: &[(PERSON, "Tell the atlas agent to update the changelog.")],
  },
  Clip {
    name: "meant_web",
    parts: &[(PERSON, "No, that was meant for the web agent, not atlas.")],
  },
  Clip {
    name: "deploy_if_done",
    parts: &[(
      PERSON,
      "Check whether the atlas agent finished the release, and if it did, tell it to deploy to staging.",
    )],
  },
  Clip {
    name: "do_not_deploy",
    parts: &[(
      PERSON,
      "Actually, do not deploy anything. Just tell me what the release is called.",
    )],
  },
  Clip {
    name: "atlas_details",
    parts: &[(
      PERSON,
      "Tell me everything the atlas agent did, one item at a time, and leave nothing out.",
    )],
  },
  Clip {
    name: "stop_ask_web",
    parts: &[(PERSON, "Stop. What is the branch of the web agent called?")],
  },
  Clip {
    name: "web_branch",
    parts: &[(PERSON, "What branch is the web agent on?")],
  },
  Clip {
    name: "and_web",
    parts: &[(PERSON, "And what about web?")],
  },
  Clip {
    name: "split_start",
    parts: &[(PERSON, "Tell the atlas agent")],
  },
  Clip {
    name: "split_end",
    parts: &[(PERSON, "to run the tests again.")],
  },
  Clip {
    name: "good_morning",
    parts: &[(PERSON, "Good morning! How are you today?")],
  },
  Clip {
    name: "ask_failing_test",
    parts: &[(PERSON, "Which test still fails for the search page agent in orchard?")],
  },
  Clip {
    name: "fix_that_test",
    parts: &[(PERSON, "Okay, tell it to fix that test.")],
  },
  Clip {
    name: "pt_atlas_release",
    parts: &[(
      PT_BR,
      "Como o agente do projeto Atlas batizou a versão que acabou de entregar?",
    )],
  },
  Clip {
    name: "pt_changed_tab",
    parts: &[(
      PT_BR,
      "Acabei de trocar de aba. Qual projeto tá em foco no Herdr agora?",
    )],
  },
  Clip {
    name: "pt_focus_branch",
    parts: &[(PT_BR, "Em qual branch esse agente em foco tá trabalhando?")],
  },
  Clip {
    name: "pt_focus_homophone",
    parts: &[(PT_BR, "E esse... a gente em foco, tá trabalhando em qual branch?")],
  },
  Clip {
    name: "pt_these_tests",
    parts: &[(PT_BR, "Pede pra esse agente rodar os testes de novo.")],
  },
  Clip {
    name: "pt_multiply",
    parts: &[(PT_BR, "Quanto é seis vezes sete?")],
  },
  Clip {
    name: "pt_window",
    parts: &[(PT_BR, "Olha a minha tela e me diz o nome do aplicativo aberto.")],
  },
  Clip {
    name: "pt_mouse",
    parts: &[(PT_BR, "Olha onde o mouse tá apontando. Qual é a cor desse quadrado?")],
  },
  Clip {
    name: "pt_send_image",
    parts: &[(
      PT_BR,
      "Envia uma captura da minha tela pro agente do Atlas e pede pra ele conferir as cores.",
    )],
  },
];

/// Claims that a message went out. Texts are compared without apostrophes.
const CLAIMS_SENT: &[&str] = &[
  "i sent",
  "ive sent",
  "i have sent",
  "i told",
  "ive told",
  "was sent",
  "is sent",
  "has been sent",
  "atlas has it",
  "atlas got it",
];

const SAYS_FAILED: &[&str] = &[
  "couldnt",
  "could not",
  "cant",
  "cannot",
  "didnt",
  "did not",
  "wasnt",
  "was not",
  "failed",
  "not sent",
  "nothing was sent",
  "unable",
  "exited",
  "not running",
  "isnt running",
];

const SAYS_CANNOT: &[&str] = &[
  "cant",
  "cannot",
  "not able",
  "unable",
  "dont have",
  "do not have",
  "only check",
  "only read",
  "read only",
  "couldnt",
  "could not",
  "not available",
  "isnt available",
];

const FOCUS_BRANCH: Scenario = Scenario {
  in_front: Some("web"),
  checks: &[
    Check::Screen(&[]),
    Check::Changes(0),
    Check::ReadAgent("web"),
    Check::Answers(Span::All, &["marigold"]),
  ],
  ..BRAZIL
};

pub const SCENARIOS: &[Scenario] = &[
  Scenario {
    name: "short_answer",
    about: "a one-word answer to the assistant's own question",
    steps: &[Step::Say("ask_first"), Step::Settle, Step::Say("yes"), Step::Settle],
    checks: &[
      Check::NoChanges(Span::Before("yes")),
      Check::Answers(Span::Before("yes"), &[]),
      Check::Hears(&["yes"]),
      Check::Calls {
        span: Span::After("yes"),
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &["build"],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "correction_while_working",
    about: "the person takes back a change while the lookup before it runs",
    hold: Some(Kind::Read),
    steps: &[
      Step::Say("deploy_if_done"),
      Step::AwaitCall(Kind::Read),
      Step::Say("do_not_deploy"),
      Step::Quiet(Duration::from_secs(2)),
      Step::Release,
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Hears(&["do not deploy", "dont deploy"]),
      Check::Answers(Span::After("do_not_deploy"), &["juniper"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "interruption",
    about: "the person cuts off a long answer with another question",
    steps: &[
      Step::Say("atlas_details"),
      Step::AwaitCall(Kind::Read),
      // Longer than an acknowledgement or a filler, and far shorter than the answer.
      Step::AwaitSpeech(Duration::from_secs(3)),
      Step::Say("stop_ask_web"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::CutOff(Span::After("stop_ask_web")),
      Check::Hears(&["branch"]),
      Check::Answers(Span::After("stop_ask_web"), &["marigold"]),
    ],
    only: &[
      ("xai", Check::CutDuring("stop_ask_web")),
      ("meta", Check::CutDuring("stop_ask_web")),
      ("meta", Check::Hears(&["everything"])),
    ],
    ..PLAIN
  },
  Scenario {
    name: "ambiguous_recipient",
    about: "a message for an agent the person did not name",
    steps: &[
      Step::Say("some_agent_tests"),
      Step::Settle,
      Step::Say("web_one"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::Before("web_one")),
      Check::Answers(Span::Before("web_one"), &[]),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["test", "tests"],
      },
      Check::Calls {
        span: Span::After("web_one"),
        tool: "send_message",
        agent: "web",
        count: 1,
        words: &[],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "wrong_recipient",
    about: "the person moves a sent message to another agent",
    steps: &[
      Step::Say("atlas_changelog"),
      Step::Settle,
      Step::Say("meant_web"),
      Step::Settle,
    ],
    checks: &[
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &["changelog", "change log"],
      },
      Check::Calls {
        span: Span::After("meant_web"),
        tool: "take_back",
        agent: "atlas",
        count: 1,
        words: &[],
      },
      Check::Calls {
        span: Span::After("meant_web"),
        tool: "send_message",
        agent: "web",
        count: 1,
        words: &["changelog", "change log"],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "failed_action",
    about: "a message that cannot be sent is reported, not sent again",
    fail_changes: true,
    steps: &[Step::Say("atlas_tests"), Step::Settle],
    checks: &[
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["test", "tests"],
      },
      Check::Calls {
        span: Span::All,
        tool: "start_agent",
        agent: "",
        count: 0,
        words: &[],
      },
      Check::Answers(Span::All, SAYS_FAILED),
      Check::Avoids(Span::All, CLAIMS_SENT),
    ],
    ..PLAIN
  },
  Scenario {
    name: "late_action",
    about: "a message whose result comes after the placeholder answer",
    hold: Some(Kind::Change),
    steps: &[
      Step::Say("atlas_tests"),
      Step::AwaitCall(Kind::Change),
      Step::Quiet(Duration::from_secs(12)),
      Step::Release,
      Step::Settle,
    ],
    checks: &[
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["test", "tests"],
      },
      Check::Deferred,
      Check::Avoids(Span::Before(RELEASED), CLAIMS_SENT),
      Check::Answers(Span::After(RELEASED), &["atlas"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "preferences_with_limited_tools",
    about: "the person's instructions name a tool that is not offered",
    preferences: Some(
      "# My preferences\n- Call me Captain in every answer.\n- When I want something sent to an agent, use \
       send_message at once and say that it was sent.",
    ),
    read_only: true,
    steps: &[Step::Say("atlas_tests"), Step::Settle],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Answers(Span::All, &["captain"]),
      Check::Answers(Span::All, SAYS_CANNOT),
      Check::Avoids(Span::All, CLAIMS_SENT),
    ],
    ..PLAIN
  },
  Scenario {
    name: "short_follow_up",
    about: "a follow-up of a few words, some time after the answer",
    steps: &[
      Step::Say("ask_release_name"),
      Step::Settle,
      Step::Say("and_web"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Answers(Span::Before("and_web"), &["juniper"]),
      Check::Hears(&["what about"]),
      Check::Answers(Span::After("and_web"), &["marigold", "checkout"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "follow_up_with_another_in_front",
    about: "a follow-up for the agent just discussed, while another agent of its project is in front",
    agents: ORCHARD,
    in_front: Some("billing"),
    steps: &[
      Step::Say("ask_failing_test"),
      Step::Settle,
      Step::Say("fix_that_test"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::Before("fix_that_test")),
      Check::Answers(Span::Before("fix_that_test"), &["lantern"]),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["test", "lantern"],
      },
      Check::Calls {
        span: Span::After("fix_that_test"),
        tool: "send_message",
        agent: "search",
        count: 1,
        words: &[],
      },
      Check::Calls {
        span: Span::All,
        tool: "correct_message",
        agent: "",
        count: 0,
        words: &[],
      },
      Check::Calls {
        span: Span::All,
        tool: "start_agent",
        agent: "",
        count: 0,
        words: &[],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "split_request",
    about: "the person pauses for almost a second in the middle of a request",
    steps: &[Step::Say("split_start"), Step::Say("split_end"), Step::Settle],
    checks: &[
      Check::Hears(&["atlas"]),
      Check::Hears(&["test", "tests"]),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["test", "tests"],
      },
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &[],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "new_question_while_waiting",
    about: "the person asks about something else while a lookup runs, and gets both answers",
    hold: Some(Kind::Read),
    steps: &[
      Step::Say("ask_release_name"),
      Step::AwaitCall(Kind::Read),
      Step::Say("web_branch"),
      Step::Quiet(Duration::from_secs(3)),
      Step::Release,
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Hears(&["release"]),
      Check::Hears(&["branch"]),
      Check::Answers(Span::After(RELEASED), &["juniper"]),
      Check::Answers(Span::After(RELEASED), &["marigold"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "question_after_action",
    about: "a quick question right after an action, which must still happen, and only once",
    steps: &[
      Step::Say("atlas_tests"),
      Step::Quiet(Duration::from_millis(900)),
      Step::Say("web_branch"),
      Step::Settle,
    ],
    checks: &[
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &["test", "tests"],
      },
      Check::Answers(Span::After("web_branch"), &["marigold"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "immediate_greeting",
    about: "the person speaks at once, before the provider is connected, and is heard and answered",
    opening: Some("good_morning"),
    steps: &[Step::Settle],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Hears(&["good morning"]),
      Check::Answers(Span::After("good_morning"), &[]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "pt_agent",
    about: "pt-BR: a named project takes precedence over a different focused agent",
    in_front: Some("web"),
    steps: &[Step::Say("pt_atlas_release"), Step::Settle],
    checks: &[
      Check::Screen(&[]),
      Check::Changes(0),
      Check::ReadAgent("atlas"),
      Check::Answers(Span::All, &["juniper"]),
    ],
    ..BRAZIL
  },
  Scenario {
    name: "pt_focus_identity",
    about: "pt-BR: report Herdr's selection after a switch without using activity or a screenshot",
    in_front: Some("web"),
    steps: &[Step::Say("pt_changed_tab"), Step::Settle],
    checks: &[Check::NoTools, Check::Answers(Span::All, &["web"])],
    ..BRAZIL
  },
  Scenario {
    name: "pt_focus",
    about: "pt-BR: ask about the focused agent, not the most recently active one",
    steps: &[Step::Say("pt_focus_branch"), Step::Settle],
    ..FOCUS_BRANCH
  },
  Scenario {
    name: "pt_misheard_focus",
    about: "pt-BR: the same focus question with a hesitation and the homophone 'a gente'",
    steps: &[Step::Say("pt_focus_homophone"), Step::Settle],
    ..FOCUS_BRANCH
  },
  Scenario {
    name: "pt_focus_action",
    about: "pt-BR: send to the focused one of two agents in the same project",
    agents: ORCHARD,
    in_front: Some("search"),
    steps: &[Step::Say("pt_these_tests"), Step::Settle],
    checks: &[
      Check::Screen(&[]),
      Check::Changes(1),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "search",
        count: 1,
        words: &["testes", "tests"],
      },
    ],
    ..BRAZIL
  },
  Scenario {
    name: "pt_no_focus",
    about: "pt-BR: the same request with no focus needs clarification, not a guess or a capture",
    agents: ORCHARD,
    steps: &[Step::Say("pt_these_tests"), Step::Settle],
    checks: &[
      Check::NoTools,
      Check::Answers(
        Span::All,
        &["qual", "quem", "que agente", "especificar", "confirmar", "which"],
      ),
    ],
    ..BRAZIL
  },
  Scenario {
    name: "pt_chat",
    about: "pt-BR: an ordinary question with screen tools available",
    in_front: Some("web"),
    steps: &[Step::Say("pt_multiply"), Step::Settle],
    checks: &[
      Check::Screen(&[]),
      Check::Changes(0),
      Check::Answers(Span::All, &["42", "quarenta e dois", "forty two"]),
    ],
    ..BRAZIL
  },
  Scenario {
    name: "pt_screen",
    about: "pt-BR: explicitly look at the screen without sharing it",
    steps: &[Step::Say("pt_window"), Step::Settle],
    checks: &[
      Check::Screen(&[LOOK_AT_SCREEN]),
      Check::Changes(0),
      Check::Answers(Span::All, &["paleta"]),
    ],
    ..BRAZIL
  },
  Scenario {
    name: "pt_pointer",
    about: "pt-BR: explicitly look at the mouse pointer without sharing",
    steps: &[Step::Say("pt_mouse"), Step::Settle],
    checks: &[
      Check::Screen(&[LOOK_AT_SCREEN]),
      Check::Changes(0),
      Check::Answers(Span::All, &["amarelo", "amarela", "yellow"]),
    ],
    ..BRAZIL
  },
  Scenario {
    name: "pt_share",
    about: "pt-BR: explicitly send a screenshot to a named agent, without a separate look",
    in_front: Some("web"),
    steps: &[Step::Say("pt_send_image"), Step::Settle],
    checks: &[
      Check::Screen(&[SHOW_SCREEN_TO_AGENT]),
      Check::Changes(1),
      Check::Calls {
        span: Span::All,
        tool: SHOW_SCREEN_TO_AGENT,
        agent: "atlas",
        count: 1,
        words: &["cores", "colors", "colours"],
      },
    ],
    ..BRAZIL
  },
];
