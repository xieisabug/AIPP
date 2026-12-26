//! 只用于独立的管家数据库操作。每次尝试必须自行结束事务，提交后不得再做可能失败的操作。
use anyhow::Result;
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};
use std::time::{Duration, Instant};

pub(super) fn immediate(conn: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

pub(super) fn is_busy(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<rusqlite::Error>().and_then(rusqlite::Error::sqlite_error_code),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

/// 只补偿 SQLite 没有等待就返回的锁冲突。已等过连接的 busy_timeout 时不再叠加等待。
/// 失败的 Transaction 离开作用域时自动回滚。仍在事务中时不能重放，也不能持锁休眠。
pub(super) fn retry_busy<T>(conn: &Connection, mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    let started = Instant::now();
    let mut delays = [10, 25, 50].into_iter();
    loop {
        let error = match attempt() {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        if !is_busy(&error) || !conn.is_autocommit() || started.elapsed() >= Duration::from_millis(250) {
            return Err(error);
        }
        let Some(delay) = delays.next() else { return Err(error) };
        std::thread::sleep(Duration::from_millis(delay));
    }
}
