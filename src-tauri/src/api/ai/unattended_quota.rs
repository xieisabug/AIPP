//! 本机后台模型请求共享的限流窗口。只记录本机提供商编号、模型和期限，不同步或保存错误正文。
use chrono::{Local, Utc};
use regex::Regex;
use rusqlite::{params, Connection};
use std::sync::LazyLock;

pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS unattended_quota(
    provider_id INTEGER NOT NULL, model TEXT NOT NULL, retry_at INTEGER NOT NULL,
    PRIMARY KEY(provider_id, model))";

pub(crate) fn blocked(conn: &Connection, provider: i64, model: &str) -> rusqlite::Result<Option<String>> {
    let until: Option<i64> = conn.query_row(
        "SELECT max(retry_at) FROM unattended_quota WHERE provider_id=?1
         AND model IN ('',?2) AND retry_at>unixepoch()", params![provider, model], |row| row.get(0),
    )?;
    Ok(until.map(notice))
}

fn notice(until: i64) -> String {
    let local = chrono::DateTime::from_timestamp(until, 0).unwrap_or_default().with_timezone(&Local);
    format!("{}，后台请求暂停至本机时间 {}", crate::db::scheduled_task_db::SKIP_QUOTA, local.format("%Y-%m-%d %H:%M:%S"))
}

fn reset_delay(error: &str) -> Option<i64> {
    static RESET: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r"(?i)resets? in\s+(?:(\d+)\s*d\s*)?(?:(\d+)\s*h\s*)?(?:(\d+)\s*m\s*)?(?:(\d+)\s*s)?"
    ).unwrap());
    let parts = RESET.captures(error)?;
    let mut delay = 0;
    for (index, scale) in [(1, 86400), (2, 3600), (3, 60), (4, 1)] {
        if let Some(value) = parts.get(index) {
            delay += value.as_str().parse::<i64>().ok()?.min(31_536_000) * scale;
        }
    }
    (delay > 0).then_some(delay)
}

pub(crate) fn retry_after(error: &str, now: i64) -> Option<i64> {
    let message = error.to_ascii_lowercase();
    for marker in ["retry-after", "retry_after", "retry after"] {
        if let Some((_, tail)) = message.split_once(marker) {
            let value = tail.trim_start_matches(['"', ' ', ':', '=', '\t']);
            let seconds = value.split(|c: char| !c.is_ascii_digit()).next().unwrap_or_default();
            if let Ok(n @ 1..=31_536_000) = seconds.parse::<i64>() {
                return Some(now + n);
            }
            if let Some(date) = value.get(..29).and_then(|v| chrono::DateTime::parse_from_rfc2822(v).ok()) {
                return Some(date.timestamp());
            }
        }
    }
    None
}

pub(crate) fn record(conn: &Connection, provider: i64, model: &str, error: &str) -> rusqlite::Result<Option<String>> {
    let go = error.contains("GoUsageLimitError") || error.contains("OpenCode Go usage limit reached");
    static RATE_LIMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(
        r#"(?i)(?:^|http\s+|status(?: code)?['":= ]+)429\b|\b429 too many requests|rate_limit_exceeded"#
    ).unwrap());
    if !go && !RATE_LIMIT.is_match(error) {
        return Ok(None);
    }
    // Go 的用量窗口跨型号共享。普通限流只影响当前型号，缺少期限时至少避开下一次分钟巡检。
    let scope = if go { "" } else { model };
    let now = Utc::now().timestamp();
    let until = reset_delay(error).map(|delay| now + delay)
        .or_else(|| retry_after(error, now))
        .unwrap_or(now + 300).clamp(now + 1, now + 31_536_000);
    conn.execute(
        "INSERT INTO unattended_quota(provider_id,model,retry_at) VALUES(?1,?2,?3)
         ON CONFLICT(provider_id,model) DO UPDATE SET retry_at=max(retry_at,excluded.retry_at)",
        params![provider, scope, until],
    )?;
    Ok(Some(notice(until)))
}

#[cfg(test)]
#[path = "unattended_quota_tests.rs"]
mod tests;
