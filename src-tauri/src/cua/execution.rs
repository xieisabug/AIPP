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

/// Wait briefly for UI settle after an action. Returns as soon as a fresh changed
/// frame arrives (after a short minimum settle), or returns the latest available frame
/// after `max_wait` WITHOUT failing — many valid actions (focus, Ctrl+C, no-op click,
/// slow network) don't immediately change pixels.
pub async fn settle_after_action(
    app: &AppHandle,
    version: Version,
    before: &Frame,
    submitted: Instant,
    point: [i32; 2],
    max_wait: Duration,
) -> Result<Arc<Frame>, String> {
    let start = Instant::now();
    let min_settle = Duration::from_millis(90);
    let mut latest = current(app, version).await?;
    loop {
        let elapsed = start.elapsed();
        if elapsed >= min_settle {
            let fresh = latest.after_at(point, submitted);
            if fresh && !before.same_image(&latest) {
                return Ok(latest);
            }
        }
        if elapsed >= max_wait {
            return Ok(latest);
        }
        sleep(Duration::from_millis(40)).await;
        latest = current(app, version).await?;
    }
}

/// Restore focus away from the CUA floating bar back to the shared window or previously
/// active target window so keyboard/UIA inspection targets the user's app instead of `cua_bar`.
pub async fn restore_target_focus(app: &AppHandle, version: Version, source: &Source) -> Result<(), String> {
    #[cfg(windows)]
    {
        let runtime = app.state::<Runtime>();
        let d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_ref().ok_or("共享已结束")?;
        let bar = app.get_webview_window(super::BAR).and_then(|b| b.hwnd().ok()).map(|h| h.0 as isize);
        if bar == Some(super::input::foreground()) && foreground_granted(live) {
            let prev = live.previous_focus;
            drop(d);
            if source.window.is_some() {
                let _ = source.focus();
            } else if let Some(target) = prev.filter(|t| source.focus_target(t.0) == Some(*t)) {
                unsafe {
                    let _ = ::windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                        ::windows::Win32::Foundation::HWND(target.0 as _),
                    );
                }
            }
            sleep(Duration::from_millis(30)).await;
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, version, source);
    }
    Ok(())
}

pub async fn apply_step(
    app: &AppHandle,
    worker: &Arc<Worker>,
    version: Version,
    frame: Arc<Frame>,
    spec: ActSpec,
    settle_ms: u64,
) -> Result<(String, Arc<Frame>), String> {
    let runtime = app.state::<Runtime>();
    let outcome = tools::execute_act(app.clone(), worker.clone(), version, frame.clone(), spec).await;
    let (summary, submitted, point) = {
        let mut d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_mut().ok_or("共享已结束")?;
        match outcome {
            Ok(text) => {
                live.task.ledger.record(text.clone());
                let pt = live.task.last_point.map_or([0, 0], |(_, point)| point);
                let at = Instant::now();
                live.task.last_point = Some((at, pt));
                (text, at, pt)
            }
            Err("foreground_required") => {
                live.task.needs_foreground = true;
                return Err("需要使用前台键鼠，请在悬浮条确认".into());
            }
            Err(reason) => return Err(reason.into()),
        }
    };
    let next_frame = if settle_ms == 0 {
        current(app, version).await?
    } else {
        settle_after_action(app, version, &frame, submitted, point, Duration::from_millis(settle_ms)).await?
    };
    Ok((summary, next_frame))
}

pub async fn direct(app: &AppHandle, worker: &Arc<Worker>, version: Version,
    source: &Source, text: &str) -> Result<Option<String>, String> {
    let runtime = app.state::<Runtime>();
    let cmd = if text == "再来一点" {
        let d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_ref().ok_or("共享已结束")?;
        let Some((prior, _)) = live.task.recent_scroll.as_ref()
            .filter(|(_, window)| *window == super::input::foreground()) else {
            return Ok(None);
        };
        let Some(mut cmd) = commands::direct(prior) else { return Ok(None) };
        cmd.repeat = 1;
        cmd
    } else if let Some(cmd) = commands::direct(text) {
        cmd
    } else { return Ok(None) };
    let scroll = matches!(cmd.kind, Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight);
    restore_target_focus(app, version, source).await?;
    let mut completed = 0;
    while completed < cmd.repeat {
        let frame = current(app, version).await?;
        let mut target = cmd.target.clone();
        let point = if let Some(label) = target.take() {
            let src = source.clone();
            let bounds = frame.transform.bounds;
            let kind = cmd.kind;
            let node = tokio::task::spawn_blocking(move || ui_tree::resolve_target(&src, bounds, &label, Some(kind), None))
                .await.ok().flatten();
            // Seamless fallback to Vision LLM if UIA cannot uniquely locate the target!
            let Some(node) = node else {
                if completed == 0 {
                    return Ok(None);
                }
                break;
            };
            target = Some(node.name);
            Some(node.center)
        } else { None };
        let spec = ActSpec {
            focus: None,
            point, target, to_target: None,
            action: Action { target_id: String::new(), kind: cmd.kind, value: cmd.value.clone(), to: None },
        };
        apply_step(app, worker, version, frame, spec, if completed + 1 < cmd.repeat { 120 } else { 350 }).await?;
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
            live.task.recent_scroll = Some((direction.into(), super::input::foreground()));
        }
    }
    Ok(Some(format!("已完成 {completed} 次{}", cmd.kind.label())))
}

pub fn foreground_granted(live: &super::live::Live) -> bool {
    live.task.foreground.load(Ordering::SeqCst)
}
