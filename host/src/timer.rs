//! "Shut down in an hour." Kept in a file, because the agent starts again when
//! someone signs out, and the phone that set it is usually long gone.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::power::Action;

/// A shutdown is announced on the PC this long before it happens.
pub const WARNING: u32 = 60;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timer {
    pub a: Action,
    at: u64,
    pub force: bool,
    /// Windows is already counting down the last minute.
    #[serde(default)]
    announced: bool,
}

pub struct Timers {
    file: PathBuf,
    set: Mutex<Option<Timer>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Timers {
    pub fn open(dir: &Path) -> Self {
        let file = dir.join("timer.json");
        let set = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        Timers { file, set: Mutex::new(set) }
    }

    fn put(&self, t: Option<Timer>) -> Result<Option<Timer>> {
        match &t {
            Some(t) => std::fs::write(&self.file, serde_json::to_vec(t)?)?,
            None if self.file.exists() => std::fs::remove_file(&self.file)?,
            None => {}
        }
        Ok(std::mem::replace(&mut *self.set.lock().unwrap_or_else(|e| e.into_inner()), t))
    }

    pub fn start(&self, a: Action, secs: u32, force: bool) -> Result<()> {
        let at = now() + secs.clamp(1, 24 * 3600) as u64;
        self.put(Some(Timer { a, at, force, announced: false })).map(|_| ())
    }

    /// Returns true when Windows has to be told to stop its countdown.
    pub fn cancel(&self) -> Result<bool> {
        Ok(self.put(None)?.is_some_and(|t| t.announced))
    }

    fn get(&self) -> Option<Timer> {
        self.set.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Seconds left for the phone; no "a" means no timer.
    pub fn info(&self) -> Value {
        match self.get() {
            Some(t) => json!({"t": "timer", "a": t.a, "left": t.at.saturating_sub(now())}),
            None => json!({"t": "timer"}),
        }
    }

    /// Call every second. Returns what has to happen now, once.
    pub fn due(&self) -> Option<Timer> {
        self.due_at(now())
    }

    fn due_at(&self, now: u64) -> Option<Timer> {
        let t = self.get()?;
        let warn = if t.a == Action::Sleep { 0 } else { WARNING as u64 };
        if now + warn < t.at && !t.announced {
            return None;
        }
        // The PC was asleep or off when it was time: do not surprise whoever
        // just turned it on.
        if now > t.at + 30 {
            let _ = self.put(None);
            return None;
        }
        if t.announced {
            return None;
        }
        let _ = self.put((warn > 0).then(|| Timer { announced: true, ..t.clone() }));
        Some(t)
    }
}

impl Timer {
    /// How long Windows should count down.
    pub fn left(&self) -> u32 {
        (self.at.saturating_sub(now()) as u32).min(WARNING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_survives_a_restart_and_happens_once() {
        let dir = std::env::temp_dir().join(format!("reach-timer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Timers::open(&dir).start(Action::Shutdown, 600, true).unwrap();
        let t = Timers::open(&dir);
        let n = now();
        assert_eq!(t.info()["a"], "shutdown");
        assert!(t.due_at(n + 500).is_none());
        assert!(t.due_at(n + 545).is_some_and(|d| d.force && d.a == Action::Shutdown));
        assert!(t.due_at(n + 546).is_none());
        assert!(t.cancel().unwrap());
        assert_eq!(t.info(), json!({"t": "timer"}));

        t.start(Action::Sleep, 600, false).unwrap();
        assert!(t.due_at(n + 590).is_none());
        assert!(t.due_at(n + 601).is_some());
        assert!(!t.cancel().unwrap());

        // Woken up long after it was due.
        t.start(Action::Shutdown, 600, false).unwrap();
        assert!(t.due_at(n + 9000).is_none());
        assert!(!dir.join("timer.json").exists());
        std::fs::remove_dir(&dir).unwrap();
    }
}
