use super::{Binding, Cipher, Session};
use std::sync::{Arc, Mutex};

struct Cached<T> {
    owner: Binding,
    result: Result<T, String>,
}

struct Credential<T>(Mutex<Option<Cached<T>>>);

impl<T: Clone> Credential<T> {
    const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn read(&self, owner: &Binding, load: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let mut slot = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(cached) = slot.as_ref().filter(|cached| cached.owner == *owner) {
            return cached.result.clone();
        }
        let result = load();
        *slot = Some(Cached { owner: owner.clone(), result: result.clone() });
        result
    }

    fn replace(&self, owner: &Binding, save: impl FnOnce() -> Result<T, String>) -> Result<(), String> {
        let mut slot = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let result = save();
        let status = result.as_ref().map(|_| ()).map_err(Clone::clone);
        *slot = Some(Cached { owner: owner.clone(), result });
        status
    }

    fn retry_blocked(&self) {
        let Ok(mut slot) = self.0.try_lock() else { return };
        if slot.as_ref().is_some_and(|cached| cached.result.is_err()) {
            *slot = None;
        }
    }

    fn forget(&self) {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }
}

static SPACE: Credential<Cipher> = Credential::new();
static SESSION: Credential<Arc<str>> = Credential::new();

pub(in crate::sync) fn retry_blocked() {
    retry_space();
    retry_session();
}

pub(super) fn retry_space() {
    SPACE.retry_blocked();
}

pub(super) fn retry_session() {
    SESSION.retry_blocked();
}

pub(super) fn forget() {
    SPACE.forget();
    SESSION.forget();
}

impl Binding {
    pub(in crate::sync) fn cipher(&self) -> Result<Cipher, String> {
        SPACE.read(self, || {
            let raw = self.entry("space")?.get_password().map_err(|error| match error {
                keyring::Error::NoEntry => "请重新导入空间密钥",
                _ => "无法读取空间密钥，请解锁系统钥匙串后点击「立即同步一次」重试",
            })?;
            Cipher::import(&self.generation, &raw)
        })
    }

    fn parse_session(&self, raw: &str) -> Result<Session, String> {
        let session: Session = serde_json::from_str(raw).map_err(|_| "请重新登录 AIPP 会员")?;
        if session.account_id != self.account {
            return Err("账号不匹配，已停止同步".into());
        }
        Ok(session)
    }

    pub(super) fn session_raw(&self) -> Result<Arc<str>, String> {
        SESSION.read(self, || {
            let raw = self.entry("session")?.get_password().map_err(|error| match error {
                keyring::Error::NoEntry => "请重新登录 AIPP 会员",
                _ => "无法读取会员登录状态，请解锁系统钥匙串后点击「立即同步一次」重试",
            })?;
            self.parse_session(&raw)?;
            Ok(raw.into())
        })
    }

    pub(super) fn session(&self) -> Result<Session, String> {
        self.parse_session(self.session_raw()?.as_ref())
    }

    pub(super) fn store(&self, kind: &str, value: &str) -> Result<(), String> {
        let save = || -> Result<(), String> {
            let entry = self.entry(kind)?;
            entry.set_password(value).map_err(|_| "无法保存到系统钥匙串")?;
            if entry.get_password().ok().as_deref() != Some(value) {
                return Err("无法验证系统钥匙串中的密钥".into());
            }
            Ok(())
        };
        match kind {
            "space" => SPACE.replace(self, || {
                let cipher = Cipher::import(&self.generation, value)?;
                save()?;
                Ok(cipher)
            }),
            "session" => SESSION.replace(self, || {
                self.parse_session(value)?;
                save()?;
                Ok(value.into())
            }),
            _ => Err("未知的同步凭据类型".into()),
        }
    }
}

#[cfg(test)]
#[path = "credentials_tests.rs"]
mod tests;
