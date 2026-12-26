//! No window handles or media here. Keep the version captured at dispatch with each reply.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Connecting,
    Active,
    Disconnected,
    Ending,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Version {
    pub session_id: u64,
    pub scope_epoch: u64,
    pub turn_rev: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    Three,
    TwoCircles,
    Search,
    Help,
}

#[derive(Debug, Default)]
pub struct Session {
    pub phase: Phase,
    pub owner: Option<i64>,
    pub version: Version,
    pub seq: u64,
    pub voice: bool,
    pub mark: Option<Mark>,
    last_reply: u64,
}

impl Session {
    pub fn start(&mut self, owner: i64) -> Result<Version, String> {
        if self.phase != Phase::Idle {
            return Err("已有正在进行的实时协助".into());
        }
        self.owner = Some(owner);
        self.version.scope_epoch = 1;
        Ok(self.connect())
    }

    fn connect(&mut self) -> Version {
        self.version.session_id += 1;
        self.version.turn_rev = 0;
        self.phase = Phase::Connecting;
        self.seq += 1;
        self.version
    }

    pub fn check(&self, expected: Version, phase: Phase) -> Result<(), String> {
        if self.version != expected || self.phase != phase {
            return Err("协助状态已变化，请重新查看当前操作".into());
        }
        Ok(())
    }

    pub fn ready(&mut self, expected: Version) -> Result<(), String> {
        self.check(expected, Phase::Connecting)?;
        self.phase = Phase::Active;
        self.seq += 1;
        Ok(())
    }

    fn invalidate(&mut self) {
        self.mark = None;
        self.last_reply = 0;
        self.version.turn_rev += 1;
        self.seq += 1;
    }

    pub fn interrupt(&mut self, expected: Version) -> Result<Version, String> {
        self.check(expected, Phase::Active)?;
        self.invalidate();
        Ok(self.version)
    }

    pub fn set_voice(&mut self, expected: Version, enabled: bool) -> Result<(), String> {
        self.check(expected, Phase::Active)?;
        if self.voice != enabled {
            self.voice = enabled;
            // Closing a microphone only ends the audio source. Already submitted
            // commands remain under pause/stop control. Fixtures retain mark reset.
            self.seq += 1;
            if !enabled { self.mark = None; }
        }
        Ok(())
    }

    pub fn annotate(&mut self, origin: Version, reply: u64, mark: Option<Mark>) -> bool {
        if self.check(origin, Phase::Active).is_err() || reply <= self.last_reply {
            return false;
        }
        self.last_reply = reply;
        self.mark = mark;
        self.seq += 1;
        true
    }

    pub fn disconnect(&mut self, expected: Version) -> Result<(), String> {
        self.interrupt(expected)?;
        self.voice = false;
        self.phase = Phase::Disconnected;
        Ok(())
    }

    pub fn reconnect(&mut self, expected: Version) -> Result<Version, String> {
        self.check(expected, Phase::Disconnected)?;
        Ok(self.connect())
    }

    pub fn change_source(&mut self, expected: Version) -> Result<Version, String> {
        if self.phase == Phase::Disconnected {
            self.check(expected,Phase::Disconnected)?;
        } else {
            self.interrupt(expected)?;
        }
        self.voice = false;
        self.version.scope_epoch += 1;
        Ok(self.connect())
    }

    // A close notification for an old window must never tear down its replacement.
    pub fn begin_end(&mut self, session_id: u64) -> bool {
        if self.version.session_id != session_id || matches!(self.phase, Phase::Idle | Phase::Ending) {
            return false;
        }
        self.invalidate();
        self.voice = false;
        self.phase = Phase::Ending;
        true
    }

    pub fn finish_end(&mut self) {
        self.phase = Phase::Idle;
        self.owner = None;
        self.seq += 1;
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
