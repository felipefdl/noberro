//! A check and a watched event use the same delivery policy. Nothing here starts a second voice turn
//! when voice is open: those updates stay with the normal pause and playback logic.

use std::sync::Arc;

use super::{Actor, Held, Mention, News, Opener, Role, SessionEvent, Update, enqueue};
use crate::config::AgentDelivery;
use crate::prompts::{self, shorten};
use crate::session::AgentNotification;

impl Held {
  /// A watch report can include terminal output and a tool handle. If the model couldn't summarize
  /// it, report the state rather than displaying the report or treating a finished turn as success.
  fn summary(&self) -> String {
    match &self.news {
      News::Ready(text) => text.clone(),
      News::Timer => self.update.text.clone(),
      News::OnRequest | News::Reading(_) | News::Reviewing(_) => self.update.about.as_ref().map_or_else(
        // A connector without an agent supplies its own display text.
        || shorten(&self.update.text, 320),
        |agent| {
          let event = match agent.state.as_str() {
            "blocked" => "needs your input",
            "error" => "stopped on an error",
            _ => "finished a turn",
          };
          format!("{} {event}.", agent.project)
        },
      ),
    }
  }

  fn notification(&self, id: u64, body: String) -> AgentNotification {
    let title = self.update.about.as_ref().map_or_else(
      || "Agent update".to_owned(),
      |agent| {
        let event = match agent.state.as_str() {
          _ if self.is_timer() => "Scheduled check",
          "blocked" => "Waiting for you",
          "error" => "Error",
          _ => "Turn finished",
        };
        format!("{}: {event}", agent.project)
      },
    );
    AgentNotification {
      id,
      agent: self.update.address().map(str::to_owned),
      title,
      body,
    }
  }
}

impl Actor {
  pub(super) fn review_for_notification(&self) -> bool {
    self.watch
      && !self.phase().is_active()
      && (self.presence == super::Presence::Background || self.config.profile.herdr.delivery != AgentDelivery::Speech)
  }

  pub(super) fn timer_report(&mut self, agent: Mention, text: String) {
    let Some(source) = self.registry.source("check_agents") else {
      return;
    };
    enqueue(
      &mut self.pending,
      Held {
        source: Arc::from(source.key()),
        update: Update {
          text,
          about: Some(agent),
          plain: None,
        },
        watch: false,
        news: News::Timer,
        detail: None,
      },
    );
    self.dispatch_updates();
  }

  pub(super) fn deliver_idle_updates(&mut self) {
    if !self.has_announced() || self.chat.is_some() || self.phase().is_active() {
      return;
    }
    let mode = if self.presence == super::Presence::Foreground {
      self.config.profile.herdr.delivery
    } else {
      AgentDelivery::Notifications
    };
    if mode != AgentDelivery::Notifications && self.pending.iter().any(Held::alerts) && self.api_key().is_some() {
      // Keep a batch together while the local reads of current work finish.
      if self
        .pending
        .iter()
        .any(|held| held.watch && matches!(held.news, News::Reading(_)))
      {
        return;
      }
      if mode == AgentDelivery::Both {
        // Keep the reports together for one announcement. The spoken response supplies the chat
        // line, so the notification gets an id of its own, not a second copy in the transcript.
        if self
          .pending
          .iter()
          .any(|held| held.watch && matches!(held.news, News::Reviewing(_)))
        {
          return;
        }
        for held in self.pending.iter().filter(|held| held.alerts()) {
          self.next_line += 1;
          self.emit(SessionEvent::AgentNotification(
            held.notification(self.next_line, held.summary()),
          ));
        }
      }
      self.start(Opener::Watch);
      return;
    }
    let reports = self.take_ready(|held| held.ready() && !matches!(held.news, News::Reviewing(_)));
    if reports.is_empty() {
      return;
    }
    self.begin_record();
    for held in reports {
      let text = held.summary();
      if let Some(log) = self.memory.log() {
        log.app(&held.update.text);
        log.assistant(self.next_line + 1, &text);
      }
      if held.alerts() && mode != AgentDelivery::Speech {
        let id = self.line(Role::Assistant, text.clone(), true);
        let mut notification = held.notification(id, text);
        if self.presence == super::Presence::Background {
          notification.title = format!("{}: {}", self.config.profile.name, notification.title);
        }
        self.emit(SessionEvent::AgentNotification(notification));
      } else {
        self.line(Role::Assistant, text, true);
      }
    }
  }

  pub(super) fn talk_about(&mut self, update: &AgentNotification) {
    let note = prompts::notification_context(update);
    // A conversation that lapsed ends first, or its end would drop the topic chosen here.
    self.begin_record();
    if let Some(address) = &update.agent {
      self.select_topic(address);
    }
    if let Some(log) = self.memory.log() {
      log.app(&note);
    }
    if self.phase().is_active() {
      self.join_in();
      if self.chat.is_none()
        && let Some(provider) = &self.provider
      {
        self.turns.meter.note(&note);
        provider.send_context(note);
      }
    } else {
      self.start(Opener::Person);
    }
  }
}
