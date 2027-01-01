//! A check and a followed agent's news use the same delivery policy. Nothing here starts a second voice turn
//! when voice is open: that news stays with the normal pause and playback logic.

use std::sync::Arc;

use super::{Actor, Held, Mention, Opener, Role, SessionEvent, Surface, enqueue};
use crate::config::AgentDelivery;
use crate::prompts;
use crate::session::AgentNotification;

impl Held {
  fn notification(&self, id: u64) -> AgentNotification {
    let title = self.agent.as_ref().map_or_else(
      || "Agent update".to_owned(),
      |agent| {
        let event = match agent.state.as_str() {
          _ if self.timer => "Scheduled check",
          "blocked" => "Waiting for you",
          "error" => "Error",
          _ => "Turn finished",
        };
        format!("{}: {event}", agent.project)
      },
    );
    AgentNotification {
      id,
      agent: self.address().map(str::to_owned),
      title,
      body: self.text.clone(),
    }
  }
}

impl Actor {
  pub(super) fn timer_report(&mut self, agent: Mention, text: String) {
    let Some(source) = self.registry.source("check_agents") else {
      return;
    };
    enqueue(
      &mut self.pending,
      Held {
        source: Arc::from(source.key()),
        agent: Some(agent),
        text,
        timer: true,
        own: false,
      },
    );
    self.dispatch_updates();
  }

  pub(super) fn deliver_idle_updates(&mut self) {
    if self.pending.is_empty() || self.chat.is_some() || self.phase().is_active() {
      return;
    }
    let mode = if self.presence == super::Presence::Foreground {
      self.config.profile.herdr.delivery
    } else {
      AgentDelivery::Notifications
    };
    if mode != AgentDelivery::Notifications && self.api_key().is_some() {
      if mode == AgentDelivery::Both {
        // The spoken response supplies the chat line, so the notification gets an id of its own, not a second
        // copy in the transcript.
        for held in &self.pending {
          self.next_line += 1;
          self.emit(SessionEvent::AgentNotification(held.notification(self.next_line)));
        }
      }
      self.start(Opener::Watch, Surface::Computer);
      return;
    }
    let news = self.take_news();
    self.begin_record();
    for held in news {
      if let Some(log) = self.memory.log() {
        log.assistant(self.next_line + 1, &held.text);
      }
      if mode == AgentDelivery::Speech {
        self.line(Role::Assistant, held.text, true);
      } else {
        let id = self.line(Role::Assistant, held.text.clone(), true);
        let mut notification = held.notification(id);
        if self.presence == super::Presence::Background {
          notification.title = format!("{}: {}", self.config.profile.name, notification.title);
        }
        self.emit(SessionEvent::AgentNotification(notification));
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
      self.change_surface(Surface::Computer);
      self.join_in();
      if self.chat.is_none()
        && let Some(provider) = &self.provider
      {
        self.turns.meter.note(&note);
        provider.send_context(note);
      }
    } else {
      self.start(Opener::Person, Surface::Computer);
    }
  }
}
