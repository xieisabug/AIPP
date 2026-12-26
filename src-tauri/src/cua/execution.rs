//! Verification and task continuation run independently of the audio transport.
use super::{
    capture::Frame, commands, input::{Action, Kind, Worker}, session::{Phase, Version},
    source::Source, tools::{self, ActSpec}, ui_tree, Runtime,
};
use std::{sync::{Arc, atomic::Ordering}, time::{Duration, Instant}};
use tauri::{AppHandle, Manager};
use tokio::time::sleep;

pub async fn current(app: &AppHandle, version: Version) -> Result<Arc<Frame>, String> {
    let runtime = app.state::<Runtime>();
    loop {
        {
            let d = runtime.0.lock().await;
            d.session.check(version, Phase::Active)?;
            let live = d.live.as_ref().ok_or("共享已结束")?;
            if live.paused_notice.is_some() || live.task.paused { return Err("已暂停".into()); }
            if live.task.hold_until.is_none_or(|at| at <= Instant::now()) {
                return live.current.clone().ok_or_else(|| "请等待共享画面就绪".into());
            }
        }
        sleep(Duration::from_millis(40)).await;
    }
}

pub async fn wait_for_change(app: &AppHandle, version: Version, before: &Frame,
    submitted: Option<(Instant, [i32; 2])>) -> Result<Arc<Frame>, String> {
    let start = Instant::now();
    loop {
        let frame = current(app, version).await?;
        let fresh = submitted.is_none_or(|(at, pt)| frame.after_at(pt, at));
        if fresh && !before.same_image(&frame) { return Ok(frame); }
        if submitted.is_none() && start.elapsed() > Duration::from_secs(30) {
            return Err("等待页面更新时没有看到变化，已暂停，可在加载完成后继续".into());
        }
        if submitted.is_some() && start.elapsed() > Duration::from_secs(4) {
            return Err("已提交，暂未看到结果。请核对后继续，未重复执行".into());
        }
        sleep(Duration::from_millis(45)).await;
    }
}

pub async fn apply(app: &AppHandle, worker: &Arc<Worker>, version: Version, frame: Arc<Frame>,
    spec: ActSpec) -> Result<Arc<Frame>, String> {
    let runtime = app.state::<Runtime>();
    let outcome = tools::execute_act(app.clone(), worker.clone(), version, frame.clone(), spec).await;
    let (submitted, point) = {
        let mut d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_mut().ok_or("共享已结束")?;
        match outcome {
            Ok(ref text) => {
                live.task.ledger.record(text.clone());
                if text.contains("已核对输入内容") {
                    live.task.ledger.pending = None;
                }
            }
            Err("foreground_required") => {
                live.task.needs_foreground = true;
                return Err("需要使用前台键鼠，请在悬浮条确认".into());
            }
            Err(reason) => return Err(reason.into()),
        }
        live.task.last_point.ok_or("缺少操作位置")?
    };
    wait_for_change(app, version, &frame, Some((submitted, point))).await
}

pub async fn direct(app: &AppHandle, worker: &Arc<Worker>, version: Version,
    source: &Source, text: &str) -> Result<Option<String>, String> {
    let runtime = app.state::<Runtime>();
    let cmd = if text == "再来一点" {
        let d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_ref().ok_or("共享已结束")?;
        let (_, prior, _) = live.task.recent_scroll.as_ref()
            .filter(|(at, _, hwnd)| at.elapsed() <= Duration::from_secs(15) && *hwnd == super::input::foreground())
            .ok_or("请先明确滚动方向和窗口")?;
        let mut cmd = commands::direct(prior).ok_or("请先明确滚动方向")?;
        cmd.repeat = 1;
        cmd
    } else if let Some(cmd) = commands::direct(text) {
        cmd
    } else { return Ok(None) };
    let scroll = matches!(cmd.kind, Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight);
    if matches!(text, "返回" | "后退" | "刷新" | "放大" | "缩小") || text.contains("标签页") {
        let name = source.name.to_lowercase();
        if source.window.is_none() || !["chrome", "firefox", "edge", "safari", "浏览器"].iter().any(|s| name.contains(s)) {
            return Err("请先选择目标浏览器窗口".into());
        }
    }
    let mut completed = 0;
    while completed < cmd.repeat {
        let frame = current(app, version).await?;
        #[cfg(windows)]
        if cmd.target.is_none() {
            let d = runtime.0.lock().await;
            d.session.check(version, Phase::Active)?;
            let live = d.live.as_ref().ok_or("共享已结束")?;
            let bar = app.get_webview_window(super::BAR).and_then(|bar| bar.hwnd().ok()).map(|h| h.0 as isize);
            if bar == Some(super::input::foreground()) {
                if !foreground_granted(live) {
                    drop(d);
                    let mut d = runtime.0.lock().await;
                    d.session.check(version, Phase::Active)?;
                    d.live.as_mut().unwrap().task.needs_foreground = true;
                    return Err("需要使用前台键鼠，请在悬浮条确认".into());
                }
                if source.window.is_some() {
                    source.focus()?;
                } else if let Some(target) = live.previous_focus.filter(|t| source.focus_target(t.0) == Some(*t)) {
                    unsafe {
                        let _ = ::windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                            ::windows::Win32::Foundation::HWND(target.0 as _));
                    }
                }
            }
        }
        let mut target = cmd.target.clone();
        let point = if let Some(label) = target.take() {
            let src = source.clone();
            let bounds = frame.transform.bounds;
            let kind = cmd.kind;
            let node = tokio::task::spawn_blocking(move || ui_tree::resolve_target(&src, bounds, &label, Some(kind), None))
                .await.map_err(|_| "读取控件失败")?.ok_or("未找到唯一目标，请说出完整名称")?;
            target = Some(node.name);
            Some(node.center)
        } else { None };
        let spec = ActSpec {
            point, target, to_target: None,
            action: Action { target_id: String::new(), kind: cmd.kind, value: cmd.value.clone(), to: None },
        };
        apply(app, worker, version, frame, spec).await?;
        completed += 1;
        let mut d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_mut().ok_or("共享已结束")?;
        if scroll {
            let direction = match cmd.kind {
                Kind::ScrollLeft => "往左滚",
                Kind::ScrollRight => "往右滚",
                Kind::ScrollUp => "往上滚",
                _ => "往下滚",
            };
            live.task.recent_scroll = Some((Instant::now(), direction.into(), super::input::foreground()));
            live.task.goal = Some(format!("按原指令「{text}」还需滚动 {} 次，先检查当前位置", cmd.repeat - completed));
        }
        live.task.ledger.record(format!("{}后画面已变化", cmd.kind.label()));
        live.task.ledger.pending = None;
    }
    Ok(Some(format!("已提交 {completed} 次{}，目标画面已更新", cmd.kind.label())))
}

pub fn foreground_granted(live: &super::live::Live) -> bool {
    live.task.foreground.load(Ordering::SeqCst)
}
