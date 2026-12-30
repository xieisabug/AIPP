//! AT-SPI targets use the accessibility bus's unique sender and object path.
//! Never route input to the application hosting the approval controls.
use super::{Dispatch, Kind, Node, Reply};
use std::time::Duration;
use zbus::{
    proxy::{Builder, CacheProperties},
    zvariant::OwnedObjectPath,
    Connection, Proxy,
};

type Object = (String, OwnedObjectPath);
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
// AtspiStateType indexes in the low word and AtspiRole from atspi-constants.h.
const ACTIVE: u32 = 1 << 1;
const FOCUSED: u32 = 1 << 12;
const SHOWING: u32 = 1 << 25;
const PASSWORD_TEXT: u32 = 40;

pub struct Desktop {
    session: Connection,
    bus: Connection,
}

async fn proxy<'a>(
    bus: &'a Connection,
    object: &'a Object,
    interface: &'static str,
) -> zbus::Result<Proxy<'a>> {
    Builder::<Proxy<'a>>::new(bus)
        .destination(object.0.as_str())?
        .path(object.1.as_str())?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

async fn flags(accessible: &Proxy<'_>) -> zbus::Result<u32> {
    let state: Vec<u32> = accessible.call("GetState", &()).await?;
    Ok(state.first().copied().unwrap_or_default())
}

impl Desktop {
    pub async fn connect() -> Result<Self, String> {
        let session = Connection::session().await.map_err(|_| "无法连接桌面会话 D-Bus")?;
        let bus = Self::connect_accessibility(&session)
            .await
            .map_err(|_| "无法连接 AT-SPI，请启用桌面辅助功能服务")?;
        Ok(Self { session, bus })
    }

    async fn connect_accessibility(session: &Connection) -> zbus::Result<Connection> {
        let service = Proxy::new(session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus").await?;
        let address: String = service.call("GetAddress", &()).await?;
        zbus::connection::Builder::address(address.as_str())?.build().await
    }

    async fn unlocked(&self) -> bool {
        let Ok(service) = Proxy::new(
            &self.session,
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
            "org.freedesktop.ScreenSaver",
        )
        .await
        else {
            return false;
        };
        let active: zbus::Result<bool> = service.call("GetActive", &()).await;
        matches!(active, Ok(false))
    }

    async fn active_window(&self) -> zbus::Result<Option<Object>> {
        let registry = Proxy::new(
            &self.bus,
            "org.a11y.atspi.Registry",
            "/org/a11y/atspi/accessible/root",
            ACCESSIBLE,
        )
        .await?;
        let apps: Vec<Object> = registry.call("GetChildren", &()).await?;
        let dbus = Proxy::new(
            &self.bus,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .await?;
        for app in apps {
            if !app.0.starts_with(':') {
                continue;
            }
            let Ok(windows): zbus::Result<Vec<Object>> =
                proxy(&self.bus, &app, ACCESSIBLE).await?.call("GetChildren", &()).await
            else {
                continue;
            };
            for window in windows {
                if window.0 != app.0 {
                    continue;
                }
                let accessible = proxy(&self.bus, &window, ACCESSIBLE).await?;
                if flags(&accessible).await.unwrap_or_default() & ACTIVE == 0 {
                    continue;
                }
                let pid: u32 = dbus.call("GetConnectionUnixProcessID", &(app.0.as_str(),)).await?;
                if pid != std::process::id() {
                    return Ok(Some(window));
                }
                return Ok(None);
            }
        }
        Ok(None)
    }

    pub async fn controls(&self) -> Option<Vec<Node>> {
        tokio::time::timeout(Duration::from_millis(1200), self.walk()).await.ok().flatten()
    }

    async fn walk(&self) -> Option<Vec<Node>> {
        if !self.unlocked().await {
            return None;
        }
        let Some(window) = self.active_window().await.ok()? else { return Some(vec![]) };
        let mut stack = vec![window.clone()];
        let mut nodes = Vec::new();
        let mut budget = 2048;
        while let Some(object) = stack.pop() {
            if budget == 0 || object.0 != window.0 {
                return None;
            }
            budget -= 1;
            let accessible = proxy(&self.bus, &object, ACCESSIBLE).await.ok()?;
            let state = flags(&accessible).await.ok()?;
            let role: u32 = accessible.call("GetRole", &()).await.ok()?;
            if role == PASSWORD_TEXT {
                if state & FOCUSED != 0 {
                    return None;
                }
                continue;
            }
            let children: Vec<Object> = accessible.call("GetChildren", &()).await.ok()?;
            if children.len() + stack.len() > budget {
                return None;
            }
            stack.extend(children);
            if state & SHOWING == 0 {
                continue;
            }
            let focused = state & FOCUSED != 0;
            let name: String = accessible.get_property("Name").await.ok()?;
            if name.is_empty() && !focused && state & (1 << 7) == 0 {
                continue;
            }
            let component = proxy(&self.bus, &object, COMPONENT).await.ok()?;
            let Ok((x, y, w, h)): zbus::Result<(i32, i32, i32, i32)> =
                component.call("GetExtents", &(0u32,)).await
            else {
                continue;
            };
            let key = format!("{}|{}|{}|{}", object.0, window.1, role, object.1);
            if let Some(node) = Node::new(key, name, [x, y, w, h], focused) {
                nodes.push(node);
            }
        }
        self.unlocked().await.then_some(nodes)
    }

    pub async fn act(&self, cmd: &Dispatch) -> Reply {
        match self.apply(cmd).await {
            Ok(true) => Reply::Applied("已提交"),
            Ok(false) => Reply::Rejected("控件不支持此操作"),
            Err(reason) => reason,
        }
    }

    async fn apply(&self, cmd: &Dispatch) -> Result<bool, Reply> {
        const CHANGED: Reply = Reply::Rejected("目标或权限已变化");
        let nodes = self.controls().await.ok_or(CHANGED)?;
        let current = nodes.iter().find(|n| n.key == cmd.node.key).ok_or(CHANGED)?;
        let parts: Vec<_> = current.key.split('|').collect();
        let [sender, window, _, path] = parts.as_slice() else { return Err(CHANGED) };
        let object = (sender.to_string(), OwnedObjectPath::try_from(*path).map_err(|_| CHANGED)?);
        let foreground = !matches!(cmd.action.kind, Kind::Click | Kind::Type);
        let interface = match cmd.action.kind {
            Kind::Click => "org.a11y.atspi.Action",
            Kind::Type => "org.a11y.atspi.EditableText",
            _ => COMPONENT,
        };
        let target = proxy(&self.bus, &object, interface).await.map_err(|_| CHANGED)?;
        let mut index = 0;
        if cmd.action.kind == Kind::Click {
            let actions: Vec<(String, String, String)> =
                target.call("GetActions", &()).await.map_err(|_| CHANGED)?;
            index = actions
                .iter()
                .position(|(action, _, _)| {
                    matches!(
                        action.to_ascii_lowercase().as_str(),
                        "press" | "click" | "activate" | "toggle"
                    )
                })
                .ok_or(Reply::Rejected("控件不支持点击"))? as i32;
        }
        let active = self.active_window().await.ok().flatten().ok_or(CHANGED)?;
        if active.0 != object.0 || active.1.as_str() != *window || !self.unlocked().await {
            return Err(CHANGED);
        }
        if cmd.action.kind == Kind::Type {
            let text =
                proxy(&self.bus, &object, "org.a11y.atspi.Text").await.map_err(|_| CHANGED)?;
            let count: i32 = text.get_property("CharacterCount").await.map_err(|_| CHANGED)?;
            if count != 0 {
                return Err(Reply::Rejected("仅支持写入空文本框"));
            }
        }
        cmd.check(current, foreground)?;
        let result: zbus::Result<bool> = match cmd.action.kind {
            Kind::Click => target.call("DoAction", &(index,)).await,
            Kind::Type => {
                target
                    .call("SetTextContents", &(cmd.action.value.as_deref().unwrap_or_default(),))
                    .await
            }
            Kind::Focus => target.call("GrabFocus", &()).await,
            Kind::ScrollUp | Kind::ScrollDown if current.focused => {
                let edge = if cmd.action.kind == Kind::ScrollUp { 2u32 } else { 3u32 };
                target.call("ScrollTo", &(edge,)).await
            }
            _ => return Ok(false),
        };
        result.map_err(|_| Reply::Status("输入结果待核对"))
    }
}
