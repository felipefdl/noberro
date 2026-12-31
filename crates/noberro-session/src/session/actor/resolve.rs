//! Built-in tools that name an agent find it the same way. The name resolves off the actor task, bounded by
//! [`LIVE_AGENTS_WAIT`], and its result is applied only while the conversation, the call and the agents source are
//! the ones it started with. Names can resolve out of order, so each family of tools keeps an [`Order`].

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use tokio::time::timeout;

use super::{
  Actor, CallResult, Internal, LIVE_AGENTS_WAIT, Mention, SessionEvent, Task, ToolRun, ToolSource, ToolState,
};
use crate::prompts;

/// The `agent` argument of every built-in tool that names one agent.
pub(super) fn agent_argument() -> Value {
  json!({
    "type": "string",
    "description": "The agent's project, name, words of its session title, or handle from a tool result. A name as heard is matched to the closest one."
  })
}

/// Which call about an agent is the latest, for one family of tools.
#[derive(Default)]
pub(super) struct Order {
  next: u64,
  cleared: u64,
  /// Remember even a cancellation until older calls have resolved.
  changed: HashMap<String, u64>,
}

impl Order {
  /// Calls still resolving belong to what was cleared.
  pub(super) fn clear(&mut self) {
    self.cleared = self.next;
    self.changed.clear();
  }

  /// The token of a new call. With no other call of the family `resolving`, nothing older can land.
  pub(super) fn begin(&mut self, resolving: bool) -> u64 {
    if !resolving {
      self.changed.clear();
    }
    self.next += 1;
    self.next
  }

  pub(super) const fn cleared(&self, token: u64) -> bool {
    token <= self.cleared
  }

  pub(super) fn superseded(&self, token: u64, address: &str) -> bool {
    self.changed.get(address).is_some_and(|newer| *newer > token)
  }

  pub(super) fn applied(&mut self, token: u64, address: String) {
    self.changed.insert(address, token);
  }
}

/// A function call as the provider made it.
pub(super) struct Asked {
  pub(super) call_id: String,
  pub(super) name: String,
  pub(super) arguments: String,
}

/// The agent a call named, with what the call asked for it.
pub(super) struct Target<T> {
  pub(super) source: Weak<dyn ToolSource>,
  pub(super) agent: Mention,
  pub(super) params: T,
}

/// A resolution back on the actor task.
pub(super) struct Resolved<T> {
  generation: u64,
  call_id: String,
  token: u64,
  result: Result<Target<T>, String>,
}

impl Actor {
  /// Whether a call to one of `names` is still running.
  pub(super) fn resolving(&self, names: &[&str]) -> bool {
    self.tools.values().any(|run| names.contains(&run.name.as_str()))
  }

  /// Starts the call and resolves the agent it names. `params` is the parsed call: the agent as given and the rest.
  pub(super) fn resolve_agent<T: Send + 'static>(
    &mut self,
    asked: Asked,
    token: u64,
    params: Result<(String, T), &'static str>,
    unavailable: &'static str,
    report: fn(Resolved<T>) -> Internal,
  ) {
    let Asked {
      call_id,
      name,
      arguments,
    } = asked;
    self.emit(SessionEvent::Tool {
      name: name.clone(),
      state: ToolState::Started {
        id: call_id.clone(),
        arguments: prompts::compact_arguments(&arguments),
      },
    });
    self.thinking();
    let generation = self.generation;
    let source = self.registry.source("check_agents");
    let internal = self.internal.clone();
    let id = call_id.clone();
    let task = Task::spawn(async move {
      let result = async {
        let source = source.ok_or(unavailable)?;
        let (agent, params) = params?;
        let resolving = source.resolve(agent).ok_or("This source cannot find agents.")?;
        let agent = timeout(LIVE_AGENTS_WAIT, resolving)
          .await
          .map_err(|_| "Finding the agent timed out.")??;
        Ok(Target {
          source: Arc::downgrade(&source),
          agent,
          params,
        })
      }
      .await;
      let _ = internal.send(report(Resolved {
        generation,
        call_id: id,
        token,
        result,
      }));
    });
    self.tools.insert(
      call_id,
      ToolRun {
        name,
        arguments,
        background: false,
        _task: task,
        deadline: None,
      },
    );
  }

  /// Answers the call with what `apply` makes of its agent, unless the conversation or the call ended meanwhile.
  pub(super) fn resolved<T>(
    &mut self,
    resolved: Resolved<T>,
    apply: impl FnOnce(&mut Self, u64, Target<T>) -> CallResult,
  ) {
    let Resolved {
      generation,
      call_id,
      token,
      result,
    } = resolved;
    if generation != self.generation || !self.tools.contains_key(&call_id) {
      return;
    }
    let result = match result {
      Err(error) => CallResult::error(error),
      Ok(target) => apply(self, token, target),
    };
    self.complete_tool(&call_id, &result);
  }

  /// The agents source, while it is still the one `source` was resolved through.
  pub(super) fn agents_source(&self, source: &Weak<dyn ToolSource>) -> Option<Arc<dyn ToolSource>> {
    self
      .registry
      .source("check_agents")
      .filter(|current| source.ptr_eq(&Arc::downgrade(current)))
  }
}
