//! Single-display native backends. OS handles stay on the capture thread.
//! Only pixels, immutable control descriptions and short-lived input tickets cross it.
#![cfg_attr(windows, allow(dead_code, unused_imports))]
use super::{
    action::{Action, Kind, Reply, Ticket},
    bounds::Bounds,
    frame::Transform,
};
use std::{
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, Mutex};

#[cfg(target_os = "macos")]
#[path = "portable/macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "linux")]
#[path = "portable/linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

pub fn wayland() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland"))
}

fn probe() -> Result<Bounds, String> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    return platform::probe();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Err("此平台没有可用的共享服务".into())
}

pub fn available() -> bool {
    probe().is_ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub rect: [i32; 4],
    pub center: [i32; 2],
    pub focused: bool,
    pub key: String,
}

impl Node {
    fn new(key: String, name: String, rect: [i32; 4], focused: bool) -> Option<Self> {
        let [x, y, w, h] = rect;
        if w <= 0 || h <= 0 || name.len() > 4096 {
            return None;
        }
        x.checked_add(w)?;
        y.checked_add(h)?;
        Some(Self { key, name, rect, center: [x + w / 2, y + h / 2], focused })
    }

    fn inside(&self, bounds: Bounds) -> bool {
        let [x, y, w, h] = self.rect;
        bounds.contains(x, y) && bounds.contains(x + w - 1, y + h - 1)
    }
}

struct Sample {
    pixels: image::RgbImage,
    nodes: Vec<Node>,
}

// Check both sides of the OS read. A lock or secure field can appear while
// the compositor is copying pixels, even if the first check succeeded.
async fn guarded_capture<T, F: std::future::Future<Output = Option<T>>>(
    mut inspect: impl FnMut() -> F,
    read: impl FnOnce() -> Result<image::RgbImage, String>,
) -> Result<Option<(image::RgbImage, T)>, String> {
    if inspect().await.is_none() {
        return Ok(None);
    }
    let pixels = read()?;
    Ok(inspect().await.map(|state| (pixels, state)))
}

struct Dispatch {
    node: Node,
    action: Action,
    ticket: Ticket,
    reply: oneshot::Sender<Reply>,
}

impl Dispatch {
    fn check(&self, current: &Node, foreground: bool) -> Result<(), Reply> {
        if self.reply.is_closed()
            || !self.ticket.valid()
            || current != &self.node
            || !current.inside(self.ticket.bounds)
            || !super::action::permitted(&self.action, &current.name)
        {
            return Err(Reply::Rejected("目标或权限已变化"));
        }
        if foreground && !self.ticket.foreground_allowed() {
            return Err(Reply::Rejected("foreground_required"));
        }
        Ok(())
    }
}

enum Command {
    Act(Dispatch),
    #[cfg(target_os = "macos")]
    Restore {
        ticket: Ticket,
        bar_focused: Box<dyn Fn() -> bool + Send>,
        reply: oneshot::Sender<bool>,
    },
}

#[derive(Default)]
struct Shared {
    commands: RwLock<Option<mpsc::Sender<Command>>>,
    nodes: RwLock<Vec<Node>>,
    size: RwLock<Option<Bounds>>,
}

pub mod source {
    use super::*;
    pub use crate::cua::bounds::Bounds;

    #[derive(Clone)]
    pub struct Source {
        pub id: String,
        pub name: String,
        pub window: Option<(u32, u64)>,
        listed: Instant,
        pub(super) bounds: Bounds,
        pub(super) view_only: bool,
        pub(super) shared: Arc<Shared>,
    }

    pub fn enumerate(_: &[isize]) -> Result<Vec<Source>, String> {
        let bounds = probe()?;
        Ok(vec![Source::new(bounds, wayland())?])
    }

    impl Source {
        pub(super) fn new(bounds: Bounds, view_only: bool) -> Result<Self, String> {
            Transform::new(bounds)?;
            let name = if view_only {
                "由系统选择共享屏幕（仅看屏）"
            } else {
                "主显示器"
            };
            Ok(Self {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.into(),
                window: None,
                listed: Instant::now(),
                bounds,
                view_only,
                shared: Arc::default(),
            })
        }
        pub fn choose(list: &[Source], id: &str, extra: &[String]) -> Result<Self, String> {
            if !extra.is_empty() {
                return Err("当前系统一次只支持一个共享范围".into());
            }
            let mut selected = list
                .iter()
                .find(|s| s.id == id && s.listed.elapsed().as_secs() < 600)
                .cloned()
                .ok_or("选择已过期，请刷新")?;
            selected.shared = Arc::default();
            Ok(selected)
        }
        pub fn fresh(&self) -> Self {
            Self { shared: Arc::default(), ..self.clone() }
        }
        pub fn bounds(&self) -> Result<Bounds, String> {
            Ok(self.shared.size.read().map_err(|_| "屏幕不可用")?.unwrap_or(self.bounds))
        }
        #[cfg(not(target_os = "macos"))]
        pub fn work_area(&self) -> Result<Bounds, String> {
            Ok(self.bounds)
        }
        pub fn overlay_regions(&self) -> Result<Vec<Bounds>, String> {
            Ok(vec![self.bounds()?])
        }
        pub fn tiles(&self) -> impl Iterator<Item = &Self> {
            std::iter::once(self)
        }
        pub fn regions(&self) -> impl Iterator<Item = Bounds> {
            self.bounds().into_iter()
        }
        pub fn includes(&self, [x, y]: [i32; 2]) -> bool {
            self.bounds().is_ok_and(|b| b.contains(x, y))
        }
        pub fn covers(&self, [x, y, w, h]: [i32; 4]) -> bool {
            w > 0
                && h > 0
                && self.includes([x, y])
                && self.includes([x.saturating_add(w - 1), y.saturating_add(h - 1)])
        }
        #[cfg(target_os = "macos")]
        pub async fn restore(
            &self,
            ticket: Ticket,
            bar_focused: impl Fn() -> bool + Send + 'static,
        ) -> bool {
            let Some(commands) = self.shared.commands.read().unwrap().clone() else { return false };
            let (reply, result) = oneshot::channel();
            let deadline = ticket.deadline;
            if commands
                .try_send(Command::Restore { ticket, bar_focused: Box::new(bar_focused), reply })
                .is_err()
            {
                return false;
            }
            matches!(tokio::time::timeout_at(deadline.into(), result).await, Ok(Ok(true)))
        }
        pub fn focus_target(&self, _: isize) -> Option<(isize, u32, u64)> {
            None
        }
        pub fn focus(&self) -> Result<(), String> {
            self.bounds().map(|_| ())
        }
    }
}

pub mod capture {
    use super::*;
    pub use crate::cua::frame::*;
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;

    type Updates = watch::Sender<Result<CaptureUpdate, String>>;

    pub(super) fn update_for(
        source: &source::Source,
        sample: Option<Sample>,
        sampled: Instant,
    ) -> Result<CaptureUpdate, String> {
        let Some(Sample { pixels, nodes }) = sample else {
            source.shared.nodes.write().unwrap().clear();
            return Ok(CaptureUpdate::Paused("屏幕受保护，已暂停共享"));
        };
        let mut bounds = source.bounds;
        if source.view_only {
            bounds.width = pixels.width() as i32;
            bounds.height = pixels.height() as i32;
        }
        let map = Transform::new(bounds)?;
        if pixels.dimensions() != (bounds.width as u32, bounds.height as u32) {
            return Err("显示范围已改变，请重新选择".into());
        }
        *source.shared.size.write().unwrap() = Some(bounds);
        *source.shared.nodes.write().unwrap() = if source.view_only { Vec::new() } else { nodes };
        Ok(CaptureUpdate::Frame(Arc::new(Frame::from_pixels(pixels, map, sampled))))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn start(
        source: source::Source,
        cancel: CancellationToken,
        #[cfg(target_os = "macos")] excluded: [u32; 2],
    ) -> Result<watch::Receiver<Result<CaptureUpdate, String>>, String> {
        let (updates, rx) = watch::channel(Ok(CaptureUpdate::Waiting));
        let (send, commands) = mpsc::channel(1);
        *source.shared.commands.write().unwrap() = Some(send);
        let runtime = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("cua-native".into())
            .spawn(move || {
                runtime.block_on(async {
                    let result = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Ok(()),
                        _ = updates.closed() => Ok(()),
                        result = run(&source, commands, &updates, #[cfg(target_os = "macos")] excluded) => result,
                    };
                    source.shared.commands.write().unwrap().take();
                    source.shared.nodes.write().unwrap().clear();
                    if let Err(reason) = result {
                        let _ = updates.send_replace(Err(reason));
                    }
                });
            })
            .map_err(|e| format!("无法启动屏幕采集：{e}"))?;
        Ok(rx)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    async fn run(
        source: &source::Source,
        mut commands: mpsc::Receiver<Command>,
        updates: &Updates,
        #[cfg(target_os = "macos")] excluded: [u32; 2],
    ) -> Result<(), String> {
        use tokio::time::{sleep_until, timeout, Instant as Clock};
        let open = platform::Backend::open(source.bounds, #[cfg(target_os = "macos")] excluded);
        let mut backend = timeout(Duration::from_secs(90), open)
            .await
            .map_err(|_| "共享授权超时，请重新连接")??;
        let mut next = Clock::now();
        loop {
            tokio::select! {
                biased;
                command = commands.recv() => {
                    let Some(command) = command else { return Ok(()) };
                    match command {
                        Command::Act(command) => {
                            let result = if let Err(rejected) = command.check(&command.node, false) {
                                rejected
                            } else {
                                backend.act(&command).await
                            };
                            let _ = command.reply.send(result);
                        }
                        #[cfg(target_os = "macos")]
                        Command::Restore {ticket,bar_focused,reply} => {
                            let restored = backend.restore(|| !reply.is_closed() && bar_focused()
                                && ticket.valid() && ticket.foreground_allowed());
                            let _ = reply.send(restored);
                        }
                    }
                    next = Clock::now();
                }
                _ = sleep_until(next) => {
                    let sampled = Instant::now();
                    let sample = timeout(Duration::from_secs(12), backend.frame()).await
                        .map_err(|_| "屏幕采集超时，请重新连接")??;
                    let update = update_for(source, sample, sampled)?;
                    let _ = updates.send_replace(Ok(update));
                    next = Clock::now() + Duration::from_millis(220);
                }
            }
        }
    }
}

pub mod native {
    pub fn escape_pressed() -> bool {
        #[cfg(target_os = "macos")]
        return super::macos::escape_pressed();
        #[cfg(not(target_os = "macos"))]
        false
    }
    pub fn chord(value: &str) -> Option<()> {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "enter"
                | "tab"
                | "escape"
                | "space"
                | "ctrl+a"
                | "ctrl+c"
                | "ctrl+f"
                | "ctrl+z"
                | "ctrl+tab"
                | "ctrl+shift+tab"
                | "ctrl+r"
                | "alt+left"
                | "pageup"
                | "pagedown"
                | "ctrl+="
                | "ctrl+-"
                | "up"
                | "down"
                | "left"
                | "right"
                | "home"
                | "end"
        )
        .then_some(())
    }
}

pub mod ui_tree {
    use super::*;
    pub fn planning_summary(
        source: &source::Source,
        bounds: Bounds,
        _goal: &str,
    ) -> (String, Option<crate::cua::vision::ControlSnapshot>) {
        (summarize(source, bounds).chars().take(2200).collect(), None)
    }
    pub fn summarize(source: &source::Source, bounds: Bounds) -> String {
        let Ok(map) = Transform::new(bounds) else { return String::new() };
        source
            .shared
            .nodes
            .read()
            .unwrap()
            .iter()
            .filter(|n| source.covers(n.rect))
            .map(|n| format!("{} {:?}", n.name, map.normalized(n.center)))
            .collect::<Vec<_>>()
            .join("，")
    }
    pub fn resolve_target(
        source: &source::Source,
        _: Bounds,
        name: &str,
        _: Option<Kind>,
        _: Option<[i32; 2]>,
    ) -> Option<Node> {
        let nodes = source.shared.nodes.read().ok()?;
        let mut matches = nodes.iter().filter(|n| n.name == name && source.covers(n.rect));
        let first = matches.next()?;
        matches.next().is_none().then(|| first.clone())
    }
    pub fn focused_point(source: &source::Source, _: Kind) -> Option<[i32; 2]> {
        source
            .shared
            .nodes
            .read()
            .ok()?
            .iter()
            .find(|n| n.focused && source.covers(n.rect))
            .map(|n| n.center)
    }
}

pub mod input {
    use super::*;
    pub use crate::cua::action::*;
    pub fn foreground() -> isize {
        0
    }

    pub struct Worker {
        source: source::Source,
        target: Mutex<Option<(String, Node)>>,
    }
    impl Worker {
        pub fn new(source: source::Source) -> Result<Self, String> {
            Ok(Self { source, target: Mutex::new(None) })
        }
        pub async fn request(&self, job: Request, ticket: Ticket) -> Reply {
            if !ticket.valid() {
                return Reply::Status("指令已失效");
            }
            if self.source.view_only {
                return Reply::Rejected("当前 Portal 会话仅共享屏幕，无法输入");
            }
            let mut target = self.target.lock().await;
            match job {
                Request::Locate { point: p, expected_click } => {
                    *target = None;
                    let nodes = self.source.shared.nodes.read().unwrap();
                    let selected = nodes
                        .iter()
                        .filter(|n| {
                            let [x, y, w, h] = n.rect;
                            self.source.covers(n.rect)
                                && p[0] >= x
                                && p[0] < x + w
                                && p[1] >= y
                                && p[1] < y + h
                        })
                        .min_by_key(|n| i64::from(n.rect[2]) * i64::from(n.rect[3]));
                    let Some(node) = selected else {
                        return Reply::Status("无法核对辅助功能控件，请检查授权");
                    };
                    if expected_click
                        .as_ref()
                        .is_some_and(|s| !crate::cua::action::target_matches(s, &node.name))
                    {
                        return Reply::Rejected("目标控件名称已变化");
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    *target = Some((id.clone(), node.clone()));
                    Reply::Located { id, name: node.name.clone(), aipp: false }
                }

                Request::Act(action) => {
                    let Some((id, node)) = target.take() else {
                        return Reply::Status("目标已失效");
                    };
                    if id != action.target_id || !permitted(&action, &node.name) {
                        return Reply::Rejected("目标或权限已变化");
                    }
                    let Some(commands) = self.source.shared.commands.read().unwrap().clone() else {
                        return Reply::Status("共享已结束");
                    };
                    let (reply, answer) = oneshot::channel();
                    let deadline = ticket.deadline;
                    if commands
                        .try_send(Command::Act(Dispatch { node, action, ticket, reply }))
                        .is_err()
                    {
                        return Reply::Status("共享已结束或正在处理其他操作");
                    }
                    match tokio::time::timeout_at(deadline.into(), answer).await {
                        Ok(Ok(result)) => result,
                        _ => Reply::Status("输入结果待核对"),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "portable_tests.rs"]
mod tests;
