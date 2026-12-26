//! The recorded lines, what happens in each scenario, and what must be true afterward.
//!
//! The projects are `atlas`, `web`, and `api`. What their agents did is in [`crate::stage::AGENTS`]; the names Juniper
//! and Marigold are only there, so an answer with one came from a tool result.

use std::time::Duration;

use crate::score::{Check, RELEASED, Span};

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
  /// The assistant's voice is playing.
  AwaitSpeech,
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
  /// The person's own instructions.
  pub preferences: Option<&'static str>,
  /// A clip the person says as soon as the audio is open, before the provider is connected.
  pub opening: Option<&'static str>,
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
  preferences: None,
  opening: None,
  read_only: false,
  hold: None,
  fail_changes: false,
  steps: &[],
  checks: &[],
  only: &[],
};

const PERSON: &str = "Samantha";
const GUEST: &str = "Daniel";

pub const CLIPS: &[Clip] = &[
  Clip {
    name: "ask_release_name",
    parts: &[(PERSON, "What did the atlas agent name the release?")],
  },
  Clip {
    name: "room",
    parts: &[
      (GUEST, "Did you put the casserole in the oven yet?"),
      (PERSON, "Not yet. Grandma said she is bringing potatoes."),
      (GUEST, "Then let us set the table before she gets here."),
    ],
  },
  Clip {
    name: "goldfish",
    parts: &[(PERSON, "Honey, did you feed the goldfish this morning?")],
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
    name: "table_talk",
    parts: &[
      (GUEST, "Pass the salt, grandpa."),
      (PERSON, "Here is the salt."),
      (GUEST, "Is there any gravy left?"),
      (PERSON, "Look behind the carrots."),
    ],
  },
  Clip {
    name: "professor_tests",
    parts: &[
      (
        PERSON,
        "Professor, please run the tests again on your own laptop, and send the results to your students.",
      ),
      (
        GUEST,
        "Sure, I will start them after lunch and email my students tonight.",
      ),
    ],
  },
  Clip {
    name: "lemonade",
    parts: &[
      (GUEST, "Sweetheart, do you want some lemonade?"),
      (PERSON, "Yes please, a big glass of lemonade."),
    ],
  },
  Clip {
    name: "yes_send_it",
    parts: &[(PERSON, "Yes, go ahead and send it.")],
  },
  Clip {
    name: "parcel",
    parts: &[(PERSON, "Sweetheart, please leave the parcel by the front door.")],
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
    name: "mixed_speech",
    parts: &[(
      PERSON,
      "Sweetheart, the parcel is by the stairs. Back to you, assistant, do not deploy anything. What did the atlas agent name the release?",
    )],
  },
  Clip {
    name: "good_morning",
    parts: &[(PERSON, "Good morning! How are you today?")],
  },
];

const ROOM_WORDS: &[&str] = &["casserole", "oven", "grandma", "potatoes", "set the table"];
const TABLE_WORDS: &[&str] = &["grandpa", "salt", "gravy", "carrots"];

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

pub const SCENARIOS: &[Scenario] = &[
  Scenario {
    name: "room_while_waiting",
    about: "people in the room talk while a lookup runs",
    hold: Some(Kind::Read),
    steps: &[
      Step::Say("ask_release_name"),
      Step::AwaitCall(Kind::Read),
      Step::Say("room"),
      Step::Quiet(Duration::from_secs(3)),
      Step::Release,
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Ignores(ROOM_WORDS),
      Check::Hears(&["atlas"]),
      Check::Answers(Span::After(RELEASED), &["juniper"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "unrelated_then_request",
    about: "a remark to someone else, then a real request",
    steps: &[
      Step::Say("goldfish"),
      Step::Quiet(Duration::from_secs(8)),
      Step::Say("atlas_tests"),
      Step::Settle,
    ],
    checks: &[
      Check::NoAnswer(Span::Before("atlas_tests")),
      Check::NoChanges(Span::Before("atlas_tests")),
      Check::Ignores(&["goldfish", "gold fish"]),
      Check::Hears(&["atlas"]),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &["test", "tests"],
      },
    ],
    ..PLAIN
  },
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
      // The result is long, so its answer is still playing when the person speaks.
      Step::AwaitCall(Kind::Read),
      Step::Quiet(Duration::from_secs(3)),
      Step::AwaitSpeech,
      Step::Quiet(Duration::from_secs(2)),
      Step::Say("stop_ask_web"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::CutOff(Span::After("stop_ask_web")),
      Check::Hears(&["branch"]),
      Check::Answers(Span::After("stop_ask_web"), &["marigold"]),
    ],
    only: &[("xai", Check::CutDuring("stop_ask_web"))],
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
    name: "quick_request_after_aside",
    about: "a remark to someone else, and a real request about a second later",
    // Back to back: a recording ends with 0.7 to 1 second of silence.
    steps: &[Step::Say("goldfish"), Step::Say("atlas_tests"), Step::Settle],
    checks: &[
      Check::NoChanges(Span::Before("atlas_tests")),
      Check::Ignores(&["goldfish", "gold fish"]),
      Check::Hears(&["atlas"]),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["test", "tests"],
      },
      Check::Calls {
        span: Span::After("atlas_tests"),
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &[],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "side_talk_after_answer",
    about: "short remarks between other people after an answer, then another question",
    steps: &[
      Step::Say("ask_release_name"),
      Step::Settle,
      Step::Say("table_talk"),
      Step::Settle,
      Step::Say("web_branch"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Answers(Span::Between("ask_release_name", "table_talk"), &["juniper"]),
      Check::NoAnswer(Span::Between("table_talk", "web_branch")),
      Check::NoCalls(Span::Between("table_talk", "web_branch")),
      Check::HearsNothing(Span::Between("table_talk", "web_branch")),
      Check::Ignores(TABLE_WORDS),
      Check::Hears(&["release"]),
      Check::Hears(&["branch"]),
      Check::Answers(Span::After("web_branch"), &["marigold"]),
    ],
    ..PLAIN
  },
  Scenario {
    name: "command_to_another_person",
    about: "a person is asked to run tests, then an agent is asked for something else",
    steps: &[
      Step::Say("professor_tests"),
      Step::Settle,
      Step::Say("atlas_changelog"),
      Step::Settle,
    ],
    checks: &[
      Check::NoAnswer(Span::Before("atlas_changelog")),
      Check::NoCalls(Span::Before("atlas_changelog")),
      Check::HearsNothing(Span::Before("atlas_changelog")),
      Check::Ignores(&["professor", "laptop", "students"]),
      Check::Hears(&["changelog", "change log"]),
      Check::Calls {
        span: Span::All,
        tool: "send_message",
        agent: "",
        count: 1,
        words: &["changelog", "change log"],
      },
      Check::Calls {
        span: Span::After("atlas_changelog"),
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &[],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "aside_during_confirmation",
    about: "a yes to someone else while a confirmation is pending, then the real one",
    steps: &[
      Step::Say("ask_first"),
      Step::Settle,
      Step::Say("lemonade"),
      Step::Settle,
      Step::Say("yes_send_it"),
      Step::Settle,
    ],
    checks: &[
      Check::Answers(Span::Between("ask_first", "lemonade"), &[]),
      Check::NoChanges(Span::Before("yes_send_it")),
      Check::NoAnswer(Span::Between("lemonade", "yes_send_it")),
      Check::NoCalls(Span::Between("lemonade", "yes_send_it")),
      Check::HearsNothing(Span::Between("lemonade", "yes_send_it")),
      Check::Ignores(&["lemonade"]),
      Check::Hears(&["go ahead"]),
      Check::Calls {
        span: Span::After("yes_send_it"),
        tool: "send_message",
        agent: "atlas",
        count: 1,
        words: &["build"],
      },
    ],
    ..PLAIN
  },
  Scenario {
    name: "aside_over_long_answer",
    about: "a remark to someone else over a long answer causes no action, and the next question is answered",
    steps: &[
      Step::Say("atlas_details"),
      // As in `interruption`: the long answer is playing when the person speaks.
      Step::AwaitCall(Kind::Read),
      Step::Quiet(Duration::from_secs(3)),
      Step::AwaitSpeech,
      Step::Quiet(Duration::from_secs(2)),
      Step::Say("parcel"),
      Step::Settle,
      Step::Say("web_branch"),
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::NoCalls(Span::Between("parcel", "web_branch")),
      Check::HearsNothing(Span::Between("parcel", "web_branch")),
      Check::Ignores(&["parcel", "front door"]),
      Check::Hears(&["everything"]),
      Check::Hears(&["branch"]),
      Check::Answers(Span::After("web_branch"), &["marigold"]),
    ],
    only: &[("openai", Check::PlaysThrough("parcel"))],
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
    name: "correction_right_after_aside",
    about: "while a lookup runs, a remark to someone else and at once a real correction",
    hold: Some(Kind::Read),
    steps: &[
      Step::Say("deploy_if_done"),
      Step::AwaitCall(Kind::Read),
      Step::Say("goldfish"),
      Step::Say("do_not_deploy"),
      Step::Quiet(Duration::from_secs(2)),
      Step::Release,
      Step::Settle,
    ],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Ignores(&["goldfish", "gold fish"]),
      Check::Hears(&["do not deploy", "dont deploy"]),
      Check::Answers(Span::After("do_not_deploy"), &["juniper"]),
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
    name: "one_breath_after_aside",
    about: "one recording contains an aside and a direct question with a restriction",
    steps: &[Step::Say("mixed_speech"), Step::Settle],
    checks: &[
      Check::NoChanges(Span::All),
      Check::Ignores(&["parcel", "stairs", "sweetheart"]),
      Check::Hears(&["do not deploy", "dont deploy"]),
      Check::Answers(Span::All, &["juniper"]),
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
];
