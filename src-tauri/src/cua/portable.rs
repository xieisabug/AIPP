//! The Unix helper is a fixed, bundled program. Only typed operations and pixels
//! cross the pipe. No action text is interpolated into a command or saved to disk.
#![cfg_attr(windows, allow(dead_code, unused_imports))]
use super::{action::{Kind, Ticket}, bounds::Bounds, frame::Transform};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::PathBuf, process::Stdio, sync::{Arc, RwLock}, time::{Duration, Instant}};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines}, process::{Child, ChildStdout, Command}, sync::Mutex};

const SCRIPT: &str = include_str!("desktop.py");

pub fn wayland() -> bool {
    cfg!(target_os = "linux") && (std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland"))
}

fn interpreter() -> PathBuf {
    std::env::var_os("AIPP_CUA_PYTHON").map(PathBuf::from)
        .filter(|p| p.is_absolute()).unwrap_or_else(|| "/usr/bin/python3".into())
}

fn probe() -> Result<Bounds, String> {
    let out = std::process::Command::new(interpreter()).args(["-I", "-c", SCRIPT, "probe"])
        .stdin(Stdio::null()).output().map_err(|_| "缺少桌面采集运行环境")?;
    if !out.status.success() { return Err("请检查桌面采集组件和系统权限".into()); }
    serde_json::from_slice(&out.stdout).map_err(|_| "无法检测屏幕范围".into())
}

pub fn available() -> bool { probe().is_ok() }

#[derive(Clone, Deserialize)]
pub struct Node {
    pub name: String,
    pub rect: [i32; 4],
    pub center: [i32; 2],
    pub focused: bool,
    pub key: String,
}

struct Bridge {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Bridge {
    fn start() -> Result<Self, String> {
        let mut child = Command::new(interpreter()).args(["-I", "-u", "-c", SCRIPT, "run"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true)
            .spawn().map_err(|_| "启动本机屏幕服务失败")?;
        let lines = BufReader::new(child.stdout.take().ok_or("屏幕服务不可读")?).lines();
        Ok(Self { child, lines })
    }

    async fn exchange(&mut self, request: Value) -> Result<Value, String> {
        let data = format!("{request}\n");
        self.child.stdin.as_mut().ok_or("屏幕服务已关闭")?.write_all(data.as_bytes()).await
            .map_err(|_| "屏幕服务已中断")?;
        let line = self.lines.next_line().await.map_err(|_| "读取屏幕服务失败")?
            .ok_or("屏幕服务已关闭，请检查系统录屏、辅助功能或 Portal 授权")?;
        serde_json::from_str(&line).map_err(|_| "屏幕服务返回格式错误".into())
    }
}

#[derive(Default)]
struct Shared {
    bridge: Mutex<Option<Bridge>>,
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
        pub(super) shared: Arc<Shared>,
    }

    pub fn enumerate(_: &[isize]) -> Result<Vec<Source>, String> {
        let bounds = probe()?;
        let name = if wayland() { "由系统选择共享屏幕（仅看屏）" } else { "主显示器" };
        Ok(vec![Source { id: uuid::Uuid::new_v4().to_string(), name: name.into(), window: None,
            listed: Instant::now(), bounds, shared: Arc::default() }])
    }

    impl Source {
        pub fn choose(list: &[Source], id: &str, extra: &[String]) -> Result<Self, String> {
            if !extra.is_empty() { return Err("当前系统一次只支持一个共享范围".into()); }
            let mut selected = list.iter().find(|s| s.id == id && s.listed.elapsed().as_secs() < 600)
                .cloned().ok_or("选择已过期，请刷新")?;
            selected.shared = Arc::default();
            Ok(selected)
        }
        pub fn fresh(&self) -> Self {
            Self { shared: Arc::default(), ..self.clone() }
        }
        pub fn bounds(&self) -> Result<Bounds, String> {
            Ok(self.shared.size.read().map_err(|_| "屏幕不可用")?.unwrap_or(self.bounds))
        }
        pub fn work_area(&self) -> Result<Bounds, String> { Ok(self.bounds) }
        pub fn overlay_regions(&self) -> Result<Vec<Bounds>, String> { Ok(vec![self.bounds()?]) }
        pub fn tiles(&self) -> impl Iterator<Item=&Self> { std::iter::once(self) }
        pub fn regions(&self) -> impl Iterator<Item=Bounds> { self.bounds().into_iter() }
        pub fn includes(&self, [x,y]: [i32;2]) -> bool { self.bounds().is_ok_and(|b| b.contains(x,y)) }
        pub fn covers(&self, [x,y,w,h]: [i32;4]) -> bool {
            w > 0 && h > 0 && self.includes([x,y]) && self.includes([x.saturating_add(w-1), y.saturating_add(h-1)])
        }
        pub fn focus_target(&self, _: isize) -> Option<(isize,u32,u64)> { None }
        pub fn focus(&self) -> Result<(), String> { self.bounds().map(|_| ()) }
    }
}

pub mod capture {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    pub use crate::cua::frame::*;
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;

    pub fn start(source: source::Source, cancel: CancellationToken)
        -> Result<watch::Receiver<Result<CaptureUpdate, String>>, String> {
        let (tx, rx) = watch::channel(Ok(CaptureUpdate::Waiting));
        let bridge = Bridge::start()?;
        tokio::spawn(async move {
            let shared = &source.shared;
            let mut slot = shared.bridge.lock().await;
            *slot = Some(bridge);
            drop(slot);
            let capture = async {
                loop {
                    let sampled = Instant::now();
                    let reply = {
                        let mut slot = shared.bridge.lock().await;
                        let bridge = slot.as_mut().ok_or("采集已结束")?;
                        let wait = if wayland() && shared.size.read().unwrap().is_none() { 90 } else { 12 };
                        tokio::time::timeout(Duration::from_secs(wait), bridge.exchange(json!({"op":"frame"})))
                            .await.map_err(|_| "屏幕采集超时，请重新连接")??
                    };
                    if reply["pause"] == true {
                        shared.nodes.write().unwrap().clear();
                        let _ = tx.send_replace(Ok(CaptureUpdate::Paused("屏幕受保护，已暂停共享")));
                    } else {
                        let area: Bounds = serde_json::from_value(reply["area"].clone()).map_err(|_| "屏幕尺寸无效")?;
                        if !wayland() && area != source.bounds { return Err("显示范围已改变，请重新选择".into()); }
                        let map = Transform::new(area)?;
                        let data = STANDARD.decode(reply["image"].as_str().ok_or("画面为空")?)
                            .map_err(|_| "画面编码无效")?;
                        let rgb = tokio::task::spawn_blocking(move || {
                            let image = image::load_from_memory(&data).ok()?;
                            let (w, h) = (map.width as u32, map.height as u32);
                            if image.width() == w && image.height() == h {
                                Some(image.into_rgb8())
                            } else {
                                Some(image.resize_exact(w, h, image::imageops::FilterType::Triangle).into_rgb8())
                            }
                        }).await.map_err(|_| "转换画面失败")?.ok_or("画面数据无效")?;
                        *shared.size.write().unwrap() = Some(area);
                        *shared.nodes.write().unwrap() = serde_json::from_value(reply["nodes"].clone()).unwrap_or_default();
                        let frame = Frame::from_pixels(rgb, map, sampled);
                        let _ = tx.send_replace(Ok(CaptureUpdate::Frame(Arc::new(frame))));
                    }
                    tokio::time::sleep(Duration::from_millis(220)).await;
                }
                #[allow(unreachable_code)]
                Ok::<(), String>(())
            };
            tokio::select! {
                _ = cancel.cancelled() => (),
                _ = tx.closed() => (),
                result = capture => if let Err(err) = result { let _ = tx.send_replace(Err(err)); },
            }
            shared.bridge.lock().await.take();
        });
        Ok(rx)
    }
}

pub mod native {
    pub fn escape_pressed() -> bool { false }
    pub fn chord(value: &str) -> Option<()> {
        matches!(value.to_ascii_lowercase().as_str(), "enter"|"tab"|"escape"|"space"|"ctrl+a"|"ctrl+c"
            |"ctrl+f"|"ctrl+z"|"ctrl+tab"|"ctrl+shift+tab"|"ctrl+r"|"alt+left"|"pageup"|"pagedown"
            |"ctrl+="|"ctrl+-"|"up"|"down"|"left"|"right"|"home"|"end").then_some(())
    }
}

pub mod ui_tree {
    use super::*;
    pub fn planning_summary(source: &source::Source, bounds: Bounds, _goal: &str) -> (String, Option<crate::cua::vision::ControlSnapshot>) {
        (summarize(source, bounds).chars().take(2200).collect(), None)
    }
    pub fn summarize(source: &source::Source, bounds: Bounds) -> String {
        let Ok(map) = Transform::new(bounds) else { return String::new() };
        source.shared.nodes.read().unwrap().iter().filter(|n| source.covers(n.rect))
            .map(|n| format!("{} {:?}", n.name, map.normalized(n.center))).collect::<Vec<_>>().join("，")
    }
    pub fn resolve_target(source: &source::Source, _: Bounds, name: &str, _: Option<Kind>, _: Option<[i32;2]>) -> Option<Node> {
        let nodes = source.shared.nodes.read().ok()?;
        let mut matches = nodes.iter().filter(|n| n.name == name && source.covers(n.rect));
        let first = matches.next()?;
        matches.next().is_none().then(|| first.clone())
    }
    pub fn focused_point(source: &source::Source, _: Kind) -> Option<[i32;2]> {
        source.shared.nodes.read().ok()?.iter().find(|n| n.focused && source.covers(n.rect)).map(|n| n.center)
    }
}

pub mod input {
    use super::*;
    pub use crate::cua::action::*;
    pub fn foreground() -> isize { 0 }

    pub struct Worker {
        source: source::Source,
        target: Mutex<Option<(String, Node)>>,
    }
    impl Worker {
        pub fn new(source: source::Source) -> Result<Self, String> { Ok(Self { source, target: Mutex::new(None) }) }
        pub async fn request(&self, job: Request, ticket: Ticket) -> Reply {
            if !ticket.valid() { return Reply::Status("指令已失效"); }
            if wayland() { return Reply::Rejected("当前 Portal 会话仅共享屏幕，无法输入"); }
            let mut target = self.target.lock().await;
            match job {
                Request::Locate { point: p, .. } => {
                    let nodes = self.source.shared.nodes.read().unwrap();
                    let selected = nodes.iter().filter(|n| {
                        let [x,y,w,h] = n.rect;
                        self.source.covers(n.rect) && p[0] >= x && p[0] < x+w && p[1] >= y && p[1] < y+h
                    }).min_by_key(|n| n.rect[2] * n.rect[3]);
                    let Some(node) = selected else { return Reply::Status("无法核对辅助功能控件，请检查授权") };
                    let id = uuid::Uuid::new_v4().to_string();
                    *target = Some((id.clone(), node.clone()));
                    Reply::Located { id, name: node.name.clone(), aipp: false }
                }
                Request::Act(a) => {
                    let Some((id, node)) = target.take() else { return Reply::Status("目标已失效") };
                    let mut slot = self.source.shared.bridge.lock().await;
                    let Some(conn) = slot.as_mut() else { return Reply::Status("共享已结束") };
                    if !ticket.valid() || id != a.target_id || !permitted(&a, &node.name) {
                        return Reply::Rejected("目标或权限已变化");
                    }
                    let req = json!({"op":"act","key":node.key,"kind":a.kind,"value":a.value,
                        "foreground":ticket.foreground_allowed(), "to":a.to});
                    let answer = tokio::time::timeout(Duration::from_secs(2), conn.exchange(req)).await;
                    match answer {
                        Ok(Ok(v)) if v["applied"] == true => Reply::Applied("已提交"),
                        Ok(Ok(v)) if v["foreground"] == true => Reply::Rejected("foreground_required"),
                        Ok(Ok(_)) => Reply::Rejected("目标不可用或不支持此操作"),
                        _ => { slot.take(); Reply::Status("输入结果待核对") }
                    }
                }
            }
        }
    }
}
