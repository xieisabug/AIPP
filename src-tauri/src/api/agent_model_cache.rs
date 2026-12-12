//! Agent 模型探测结果缓存。
//!
//! Codex、Pi 等 Agent 的模型列表要冷启动一次本机 CLI 才拿得到（Pi 约 0.5s；Codex 的
//! `model/list` 每次都联网刷新，网络差时要等约 5s 超时）。同一份配置的模型列表很少变化，
//! 所以：有缓存直接返回；缓存超过 `fresh_for` 时仍先返回，同时后台重新探测，下次读取拿到
//! 新结果；后台探测失败就丢弃缓存，下次同步探测，把真实错误交给界面。同一配置的并发冷读取
//! 共用一次探测。
//!
//! 启动配置变化时使用新键。同一路径的 CLI 升级后由安装入口主动清空对应的缓存。
//! 键里可能含环境变量里的凭据，只放在内存里，不要写进日志。

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tracing::warn;

struct Entry<T> {
    value: T,
    fetched_at: Instant,
    refreshing: bool,
}

struct Slot<T> {
    entry: Mutex<Option<Entry<T>>>,
    gate: tokio::sync::Mutex<()>,
}

impl<T> Slot<T> {
    fn entry(&self) -> MutexGuard<'_, Option<Entry<T>>> {
        self.entry.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct ProbeCache<T> {
    fresh_for: Duration,
    slots: Mutex<HashMap<String, Arc<Slot<T>>>>,
}

impl<T: Clone + Send + 'static> ProbeCache<T> {
    pub(crate) fn new(fresh_for: Duration) -> Self {
        Self { fresh_for, slots: Mutex::default() }
    }

    /// 让在途的旧进程只写入已移除的槽位。新请求不用等待旧进程退出。
    pub(crate) fn clear(&self) {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    fn slot(&self, key: String) -> Arc<Slot<T>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
            .entry(key).or_insert_with(|| Arc::new(Slot {
                entry: Mutex::new(None),
                gate: tokio::sync::Mutex::new(()),
            })).clone()
    }

    /// 返回 `key` 对应的探测结果；没有缓存时执行 `probe` 并缓存成功结果，失败不缓存。
    pub(crate) async fn get_or_probe<F, Fut>(&'static self, key: String, probe: F) -> Result<T, String>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        self.get_or_probe_with_refresh(key, probe, |_, _| {}).await
    }

    pub(crate) async fn get_or_probe_with_refresh<F, Fut>(
        &'static self, key: String, probe: F, on_refresh: impl FnOnce(&T, &T) + Send + 'static,
    ) -> Result<T, String>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let slot = self.slot(key);
        if let Some((value, refresh)) = self.cached(&slot) {
            if refresh {
                Self::refresh_in_background(slot, probe, on_refresh);
            }
            return Ok(value);
        }
        let _turn = slot.gate.lock().await;
        // 等锁期间可能已有调用方探测完成
        if let Some(entry) = slot.entry().as_ref() {
            return Ok(entry.value.clone());
        }
        let value = probe().await?;
        *slot.entry() = Some(Entry { value: value.clone(), fetched_at: Instant::now(), refreshing: false });
        Ok(value)
    }

    /// 命中时返回缓存值，以及是否由本次调用发起后台刷新（过期且还没有刷新在进行）。
    fn cached(&self, slot: &Slot<T>) -> Option<(T, bool)> {
        let mut current = slot.entry();
        let entry = current.as_mut()?;
        let refresh = !entry.refreshing && entry.fetched_at.elapsed() >= self.fresh_for;
        if refresh {
            entry.refreshing = true;
        }
        Some((entry.value.clone(), refresh))
    }

    fn refresh_in_background<F, Fut>(slot: Arc<Slot<T>>, probe: F, on_refresh: impl FnOnce(&T, &T) + Send + 'static)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        tokio::spawn(async move {
            match probe().await {
                Ok(value) => {
                    let old = slot.entry().replace(Entry {
                        value: value.clone(), fetched_at: Instant::now(), refreshing: false,
                    });
                    if let Some(previous) = old {
                        on_refresh(&previous.value, &value);
                    }
                }
                Err(error) => {
                    warn!(error = %error, "Agent model refresh failed; dropping cached models so the next read probes again");
                    *slot.entry() = None;
                }
            }
        });
    }
}

#[cfg(test)]
#[path = "agent_model_cache_tests.rs"]
mod tests;
