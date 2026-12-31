//! Two independent scripted conversations behind the same listener.

use std::sync::Arc;

use noberro_remote::{ActiveConversation, AudioSwitch, ProfileChoice, ProfileEntry, ProfileError, ProfileState, Route};
use noberro_session::{BoxFuture, ProfileId, RouteInfo};
use tokio::sync::Mutex;

use super::scripted::{self, Answer, Scripted};
use super::speed::MemorySpeed;

pub struct Assistant {
  info: RouteInfo,
  pub conversation: Arc<Scripted>,
  pub switch: AudioSwitch,
}

impl Assistant {
  fn new(info: RouteInfo, answer: Answer) -> Self {
    let switch = AudioSwitch::new(Arc::new(|_| Err("no audio on this computer".to_owned())));
    let conversation = Scripted::spawn_with(switch.opener(), answer);
    Self {
      info,
      conversation,
      switch,
    }
  }

  fn route(&self) -> Route {
    Route::new(self.info.clone(), self.conversation.clone(), self.switch.clone())
  }
}

pub struct MemoryProfiles {
  pub coding: Assistant,
  home: Assistant,
  selected: Mutex<ProfileId>,
  pub active: ActiveConversation,
  pub speed: Arc<MemorySpeed>,
}

impl MemoryProfiles {
  pub fn new(answer: Answer) -> Self {
    let coding = Assistant::new(scripted::agents(), answer);
    let home = Assistant::new(
      RouteInfo {
        profile: "home".into(),
        name: "Home".into(),
        buttons: Vec::new(),
        generation: 2,
      },
      answer,
    );
    Self {
      selected: Mutex::new(coding.info.profile.clone()),
      active: ActiveConversation::new(Some(coding.route())),
      speed: Arc::new(MemorySpeed::default()),
      coding,
      home,
    }
  }

  fn state(&self, id: ProfileId) -> ProfileState {
    ProfileState {
      active: Some(id),
      profiles: [&self.coding.info, &self.home.info]
        .into_iter()
        .map(|info| ProfileEntry {
          id: info.profile.clone(),
          name: info.name.clone(),
        })
        .collect(),
    }
  }

  pub async fn goodbye(&self) {
    let assistant = if *self.selected.lock().await == self.coding.info.profile {
      &self.coding
    } else {
      &self.home
    };
    assistant.conversation.goodbye().await;
  }
}

impl ProfileChoice for MemoryProfiles {
  fn list(&self) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    Box::pin(async { Ok(self.state(self.selected.lock().await.clone())) })
  }

  fn choose(&self, id: ProfileId) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    Box::pin(async move {
      let assistant = [&self.coding, &self.home]
        .into_iter()
        .find(|assistant| assistant.info.profile == id)
        .ok_or(ProfileError::UnknownProfile)?;
      let mut selected = self.selected.lock().await;
      if *selected != id {
        self.active.select(Some(assistant.route())).await;
        self.speed.select(id.as_str(), "xai");
        selected.clone_from(&id);
      }
      drop(selected);
      Ok(self.state(id))
    })
  }
}
