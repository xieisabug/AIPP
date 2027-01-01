//! Verification and task continuation run independently of the audio transport.
use super::{
    capture::Frame, input::{Kind, Worker}, session::{Phase, Version},
    source::Source, tools::{self, ActSpec}, Runtime,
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
    #[cfg(target_os = "macos")]
    {
        let Some(bar) = app.get_webview_window(super::BAR) else { return Ok(()) };
        if !bar.is_focused().unwrap_or(false) { return Ok(()); }
        let runtime = app.state::<Runtime>();
        let ticket = {
            let d = runtime.0.lock().await;
            d.session.check(version, Phase::Active)?;
            let live = d.live.as_ref().ok_or("共享已结束")?;
            if !foreground_granted(live) { return Ok(()); }
            super::action::Ticket {
                cancel: live.task.token.clone(),
                foreground_allowed: live.task.foreground.clone(),
                epoch: live.epoch.clone(),
                version,
                deadline: Instant::now() + Duration::from_millis(1500),
                bounds: source.bounds()?,
            }
        };
        if source.restore(ticket, move || bar.is_focused().unwrap_or(false)).await {
            // Wait for the first frame sampled after switching back to the target.
            let switched = Instant::now();
            while switched.elapsed() < Duration::from_millis(1500) {
                sleep(Duration::from_millis(50)).await;
                if current(app, version).await?.sampled >= switched { break; }
            }
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (app, version, source);
    }
    Ok(())
}

pub(super) struct Step {
    pub feedback: String,
    pub next: Arc<Frame>,
    pub pinned: bool,
    pub recheck_click: bool,
    pub click_name_mismatch: bool,
}

pub(super) fn click_change(before: &Frame, after: &Frame, point: [i32; 2], submitted: Instant) -> Option<bool> {
    (before.transform == after.transform && after.after_at(point, submitted))
        .then(|| !before.stable_at(after, point))
}

pub(super) async fn apply_step(
    app: &AppHandle,
    worker: &Arc<Worker>,
    version: Version,
    frame: Arc<Frame>,
    before: &Frame,
    spec: ActSpec,
    mut motion: Option<&mut tools::Motion>,
) -> Result<Step, String> {
    let runtime = app.state::<Runtime>();
    let kind = spec.action.kind;
    let outcome = tools::execute_act(app.clone(), worker.clone(), version, frame, spec, motion.as_deref_mut()).await;
    let pinned = motion.as_ref().is_some_and(|retry| retry.pinned);
    let (applied, submitted, point) = {
        let mut d = runtime.0.lock().await;
        d.session.check(version, Phase::Active)?;
        let live = d.live.as_mut().ok_or("共享已结束")?;
        match outcome {
            Ok(applied) => {
                live.task.ledger.record(applied.summary.clone());
                let pt = live.task.last_point.map_or([0, 0], |(_, point)| point);
                let at = Instant::now();
                live.task.last_point = Some((at, pt));
                (applied, at, pt)
            }
            Err("foreground_required") => {
                live.task.needs_foreground = true;
                return Err("需要使用前台键鼠，请在悬浮条确认".into());
            }
            Err(tools::TARGET_CHANGED) if motion.is_some_and(|retry| retry.next.is_some()) => {
                return Err("目标附近画面变化，本次未执行。请核对新截图；如果只是视频或轮播且目标仍在原位，可再次给出同一动作和坐标。".into());
            }
            Err(reason) if pinned && reason != tools::TARGET_CHANGED => {
                return Err(format!("动态画面操作未能确认，已暂停，请核对结果：{reason}"));
            }
            Err(reason) => return Err(reason.into()),
        }
    };
    let settle_ms = match kind {
        _ if pinned => 1500,
        Kind::Type | Kind::Move | Kind::Focus => 120,
        _ => 380,
    };
    let next_frame = settle_after_action(app, version, before, submitted, point, Duration::from_millis(settle_ms)).await?;
    if pinned && !next_frame.after_at(point, submitted) {
        return Err("动态画面操作已提交，未收到操作后的新画面，已暂停，请核对结果".into());
    }
    let mut feedback = format!("已提交：{}", applied.summary);
    let click_name_mismatch = applied.click_name_mismatch;
    let mut recheck_click = click_name_mismatch;
    if kind == Kind::Click {
        let changed = click_change(before, &next_frame, point, submitted);
        super::diagnostics::record(version, "click_observed", &[
            ("fresh", changed.is_some() as u64), ("patch_changed", (changed == Some(true)) as u64),
        ]);
        recheck_click |= changed != Some(true);
        feedback.push_str(match changed {
            Some(true) => "，落点附近有变化，请核对实际状态",
            Some(false) => "，落点附近未见明显变化，请核对原图并重新定位，不要原位重复点击",
            None => "，尚未取到点击后的新画面，效果未知，请先核对，不要重复点击",
        });
    }
    if click_name_mismatch {
        feedback.push_str("。实际控件与预期名称不同，本批后续动作未执行，请根据新截图继续。");
    }
    Ok(Step { feedback, next: next_frame, pinned, recheck_click, click_name_mismatch })
}

pub fn foreground_granted(live: &super::live::Live) -> bool {
    live.task.foreground.load(Ordering::SeqCst)
}
