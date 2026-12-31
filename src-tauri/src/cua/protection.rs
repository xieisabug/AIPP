#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowKind {
    Workspace,
    Artifact,
}

pub(crate) fn window_kind(label: &str) -> Option<WindowKind> {
    match label {
        super::HOST | "chat_ui" | "ask" | "config" | "schedule" | "artifact_collections" => {
            Some(WindowKind::Workspace)
        }
        "artifact" | "artifact_preview" => Some(WindowKind::Artifact),
        _ => None,
    }
}

pub(super) const PASSWORD_FOCUS: &str = "检测到密码输入框，已暂停共享画面";
pub(super) const BLOCKED_WINDOW: &str = "目标点位于实时协助控件或受保护的 AIPP 窗口，请移开遮挡后重试";

pub(super) fn check_control(password: bool, disabled: bool) -> Result<(), &'static str> {
    if password {
        return Err("密码框需要手动操作");
    }
    if disabled {
        return Err("目标控件已禁用");
    }
    Ok(())
}

#[cfg(test)]
#[path = "protection_tests.rs"]
mod tests;
