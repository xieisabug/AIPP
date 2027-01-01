//! Target-independent command contract and final dispatch ticket.
use super::{native, session::Version, source::Bounds};
use serde::Deserialize;
use std::{sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc}, time::Instant};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Click,
    DoubleClick,
    RightClick,
    MiddleClick,
    Move,
    Drag,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
    Type,
    Key,
    Focus,
}

impl Kind {
    pub(super) fn is_click(self) -> bool {
        matches!(self, Self::Click | Self::DoubleClick | Self::RightClick | Self::MiddleClick)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Click => "点击",
            Self::DoubleClick => "双击",
            Self::RightClick => "右击",
            Self::MiddleClick => "中键点击",
            Self::Move => "移动",
            Self::Drag => "拖动",
            Self::ScrollUp => "向上滚动",
            Self::ScrollDown => "向下滚动",
            Self::ScrollLeft => "向左滚动",
            Self::ScrollRight => "向右滚动",
            Self::Type => "输入",
            Self::Key => "按键",
            Self::Focus => "聚焦",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Action {
    pub target_id: String,
    pub kind: Kind,
    pub value: Option<String>,
    pub to: Option<[i32; 2]>,
}

/// True if a mutating action targets a sensitive financial/credential/destructive control
/// that warrants an inline 1-click user confirmation instead of silently running or hard-killing.
pub fn is_sensitive(action: &Action, name: &str) -> bool {
    if matches!(
        action.kind,
        Kind::Move | Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight
    ) {
        return false;
    }
    let lower = name.to_lowercase();
    [
        "支付",
        "付款",
        "转账",
        "永久删除",
        "密码",
        "验证码",
        "购买",
        "下单",
        "password",
        "payment",
        "transfer",
        "purchase",
        "checkout",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

/// AIPP approval cards can appear inside ordinary chat windows. Ask on
/// the separate toolbar before activating them, including unnamed buttons.
pub fn needs_aipp_confirmation(action: &Action, name: &str) -> bool {
    match action.kind {
        Kind::Move | Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight => false,
        Kind::Key => action.value.as_deref().is_some_and(|key| {
            matches!(key.to_ascii_lowercase().rsplit('+').next().map(str::trim), Some("enter" | "space" | "return"))
        }),
        _ => name.trim().is_empty() || ["允许", "批准", "同意", "授权", "确认执行", "危险模式", "保险箱", "密钥"]
            .iter().any(|word| name.contains(word)),
    }
}

// A semantic hit must agree with the requested control. A canvas with no
// accessible name still depends on the independent visual stability checks.
pub(super) fn target_matches(expected: &str, actual: &str) -> bool {
    fn normalize(text: &str) -> String {
        let value = text.trim().to_lowercase();
        for suffix in ["托盘图标", "桌面快捷方式", "快捷方式", "图标", "按钮", "菜单项", "空白处"] {
            if let Some(base) = value.strip_suffix(suffix).filter(|s| !s.trim().is_empty()) {
                return base.trim().to_owned();
            }
        }
        value
    }
    let expected = normalize(expected);
    let actual = normalize(actual);
    actual.is_empty() || expected == actual || actual.strip_prefix(&expected).is_some_and(|rest|
        rest.starts_with([' ', '（', '(', '：', ':', '，', ',']))
}

/// Validate action parameters and block sensitive labels when caller does not handle confirmation.
pub fn permitted(action: &Action, name: &str) -> bool {
    if is_sensitive(action, name) {
        return false;
    }
    valid_args(action)
}

/// Structural argument validation (independent of sensitive-label confirmation).
pub fn valid_args(action: &Action) -> bool {
    if (action.kind == Kind::Drag) != action.to.is_some() {
        return false;
    }
    match action.kind {
        Kind::Type => action
            .value
            .as_deref()
            .is_some_and(|v| !v.is_empty() && v.len() <= crate::cua::TEXT_BYTES && !v.chars().any(char::is_control)),
        Kind::Key => action.value.as_deref().is_some_and(|v| v.len() <= crate::cua::TEXT_BYTES && native::chord(v).is_some()),
        _ => action.value.as_deref().is_none_or(str::is_empty),
    }
}

#[derive(Clone)]
pub struct Ticket {
    pub cancel: CancellationToken,
    pub epoch: Arc<AtomicU64>,
    pub version: Version,
    pub deadline: Instant,
    pub bounds: Bounds,
    /// Live user authorization for global (foreground) input. Read on every
    /// gate check, never cached, so revoking it mid-action stops the next step.
    pub foreground_allowed: Arc<AtomicBool>,
}

impl Ticket {
    pub fn check(&self) -> Result<(), &'static str> {
        if self.cancel.is_cancelled() || self.epoch.load(Ordering::SeqCst) != self.version.turn_rev {
            return Err("当前指令已结束或被新指令替换");
        }
        if Instant::now() >= self.deadline {
            return Err("操作响应超时");
        }
        Ok(())
    }

    pub fn valid(&self) -> bool {
        self.check().is_ok()
    }

    pub fn foreground_allowed(&self) -> bool {
        self.foreground_allowed.load(Ordering::SeqCst)
    }
}

pub enum Request {
    Locate {
        point: [i32; 2],
        expected_click: Option<String>,
        #[cfg(windows)]
        visual_click: bool,
        #[cfg(target_os = "macos")]
        focus_window: Option<isize>,
    },
    Act(Action),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    pub window: isize,
    pub pid: u32,
    pub bounds: Bounds,
    pub control: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Located { id: String, name: String, aipp: bool, surface: Option<Surface> },
    Status(&'static str),
    Applied(&'static str),
    /// Action was not performed and nothing was sent; the code is one of
    /// [`FOREGROUND_REQUIRED`] or [`FOREGROUND_UNVERIFIED`].
    Rejected(&'static str),
}
