//! A speaking speed held in memory behind the [`SpeedSetting`] seam, for the tests and the `loopback` example:
//! adjustable, starting at 1, with the computer's presets and range.

use std::sync::{Mutex, MutexGuard, PoisonError};

use noberro_remote::{SpeedError, SpeedSetting, SpeedState};
use noberro_session::BoxFuture;
use noberro_session::config::Speed;

/// The setting, and whether saving it fails.
pub struct MemorySpeed(Mutex<Inner>);

struct Inner {
  state: SpeedState,
  saves_fail: bool,
}

impl Default for MemorySpeed {
  fn default() -> Self {
    Self(Mutex::new(Inner {
      state: SpeedState {
        speed: Speed::NORMAL,
        adjustable: true,
      },
      saves_fail: false,
    }))
  }
}

impl MemorySpeed {
  /// Whether the voice can change its speed, as a provider without that ability says.
  pub fn set_adjustable(&self, adjustable: bool) {
    self.inner().state.adjustable = adjustable;
  }

  /// Makes every change fail to save, as a config file that cannot be written does.
  pub fn fail_saves(&self, fail: bool) {
    self.inner().saves_fail = fail;
  }

  /// The speed in effect.
  pub fn current(&self) -> Speed {
    self.inner().state.speed
  }

  fn inner(&self) -> MutexGuard<'_, Inner> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }
}

impl SpeedSetting for MemorySpeed {
  fn speed(&self) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    let state = self.inner().state;
    Box::pin(async move { Ok(state) })
  }

  fn set_speed(&self, speed: Speed) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    let mut inner = self.inner();
    let result = if !inner.state.adjustable {
      Err(SpeedError::NotAdjustable)
    } else if inner.saves_fail {
      Err(SpeedError::Failed("the setting could not be saved".to_owned()))
    } else {
      inner.state.speed = speed;
      Ok(inner.state)
    };
    drop(inner);
    Box::pin(async move { result })
  }
}
