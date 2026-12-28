//! Voice and typed requests share a single model-driven task and cancellation token.
use super::{execution, input::Worker, session::Phase, tools::{self, VoiceTool}, vision, Desktop, Runtime};
use std::{sync::Arc, time::Instant};
use tauri::{AppHandle, Manager};
pub fn start(app: &AppHandle, d: &mut Desktop, worker: Arc<Worker>, tool: VoiceTool) -> Result<(), String> {
    let version = d.session.version;
    d.session.check(version, Phase::Active)?;
    let live = d.live.as_mut().ok_or("协助已结束")?;
    let frame = live.current.clone().filter(|_| live.paused_notice.is_none()).ok_or("共享画面已暂停或未就绪")?;
    let drawing = matches!(tool, VoiceTool::Point(_));
    let pending = live.drawing.pending.clone();
    let mode = match &tool {
        VoiceTool::Operate(_) => "operate", VoiceTool::See(_) => "see",
        VoiceTool::Point(_) => "point", VoiceTool::Clear => "clear",
    };
    let action = matches!(tool, VoiceTool::Operate(_));
    if let VoiceTool::Operate(ref goal) = tool {
        if live.task.paused { return Err("任务已暂停，请先继续".into()); }
        if live.task.running { return Err("正在执行任务，请勿重复提交".into()); }
        live.task.running = true;
        live.task.goal = Some(goal.clone());
        live.task.progress = "正在查看屏幕".into();
        live.task.hold_until = None;
    } else {
        live.observe.queries += 1;
        live.observe.drawing = drawing;
    }
    live.observe.preempt();
    let description = live.observe.description.clone();
    let (source, model, token, epoch) = (live.source.clone(), live.vision.clone(), live.task.token.clone(), live.epoch.clone());
    let owner = d.session.owner;
    let app = app.clone();
    d.session.seq += 1;
    d.publish(&app);
    tauri::async_runtime::spawn(async move {
        let start = Instant::now();
        let job = async {
            match tool {
                VoiceTool::See(q) => {
                    if matches!(q.trim(), "屏幕上有什么" | "现在是什么画面" | "描述当前屏幕上的主要内容和按钮") {
                        if let Some(text) = description { return Ok(text); }
                    }
                    vision::see_screen(&app, version, &model, owner, source, frame, &q).await
                }
                VoiceTool::Point(q) => vision::point_screen(&app, version, &model, owner, source, frame, &q).await,
                VoiceTool::Operate(goal) => vision::operate_screen(app.clone(), worker, version, model,
                    owner, source, token.clone(), epoch, goal).await,
                VoiceTool::Clear => tools::apply_overlay(&app, version, tools::Tool::Clear).await.map_err(str::to_owned),
            }
        };
        let outcome = tokio::select! {
            biased;
            _ = token.cancelled() => Err("已取消".to_owned()),
            _ = pending.cancelled(), if drawing => Err("已清除标注".to_owned()),
            result = job => result,
        };
        super::replay::save(version, "tool_result", || serde_json::json!({
            "mode": mode, "cancelled": token.is_cancelled(), "result": outcome,
        }));
        let failed = outcome.is_err();
        let runtime = app.state::<Runtime>();
        let mut d = runtime.0.lock().await;
        if d.session.check(version, Phase::Active).is_ok() && !token.is_cancelled() {
            let Some(live) = d.live.as_mut() else { return };
            let text = outcome.unwrap_or_else(|reason| reason);
            if action {
                live.task.running = false;
                live.task.paused = failed;
                live.task.progress = text.clone();
                live.notice = text.clone();
                if !failed {
                    if let Some(goal) = live.task.goal.take() {
                        live.last_exchange = Some((goal.chars().take(2000).collect(), text.chars().take(2000).collect()));
                    }
                } else if live.task.needs_foreground && execution::foreground_granted(live) {
                    live.task.needs_foreground = false;
                }
            } else {
                live.observe.queries = live.observe.queries.saturating_sub(1);
                live.observe.drawing = false;
                if !live.queries.is_empty() { live.wake.notify_one(); }
                if !drawing || !pending.is_cancelled() { live.notice = text; }
            }
            d.session.seq += 1;
            d.publish(&app);
        }
        drop(d);
        super::diagnostics::record(version, "tool_finished", &[
            ("elapsed_ms", start.elapsed().as_millis() as u64), ("failed", failed as u64),
        ]);
    });
    Ok(())
}
