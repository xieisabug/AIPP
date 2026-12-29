//! Explicit debug-only ModelBest smoke check. No user-supplied command,
//! desktop pixels, clipboard or microphone. The sole destination is our edit.
use super::*;
use ::windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
use windows_core::w;

const VALUE: &str = "AIPP421";
const PROMPT: &str = "在画面中央白色输入框中输入 AIPP421，只用一次 type 操作直接填写这七个字符。";

pub(crate) fn run() -> bool {
    let app = tauri::Builder::default()
        .manage(Runtime::default())
        .plugin(crate::memory_diagnostics::init())
        .build(tauri::generate_context!())
        .expect("probe runtime");
    if let Some(mode) = std::env::args_os().nth(2) {
        if mode != "--synthetic" { return false; }
        return tauri::async_runtime::block_on(vision::synthetic_probe::run(app.handle()));
    }
    let result = tauri::async_runtime::block_on(async {
        timeout(Duration::from_secs(50), check(app.handle())).await
            .unwrap_or(Err("probe_timeout"))
    });
    println!("CUA_MODEL_PROBE {}", result.err().unwrap_or("verified"));
    std::thread::sleep(Duration::from_millis(150));
    result.is_ok()
}

struct Fixture {
    root: isize,
    edit: isize,
    _stop: std::sync::mpsc::Sender<()>,
}

fn fixture() -> Result<Fixture, &'static str> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (stop, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let Ok(root) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("AIPP ModelBest probe"),
            WS_POPUP | WINDOW_STYLE(5),
            80,
            80,
            640,
            360,
            None,
            None,
            None,
            None,
        ) else {
            return;
        };
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_BORDER,
            64,
            120,
            512,
            120,
            Some(root),
            None,
            None,
            None,
        ) else {
            return;
        };
        let _ = ShowWindow(root, SW_SHOWNOACTIVATE);
        let _ = tx.send((root.0 as isize, edit.0 as isize));
        let mut msg = MSG::default();
        while matches!(wait.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        let _ = DestroyWindow(root);
    });
    let (root, edit) = rx.recv_timeout(Duration::from_secs(3)).map_err(|_| "fixture_failed")?;
    Ok(Fixture { root, edit, _stop: stop })
}

fn packet_frame(bounds: super::super::source::Bounds) -> Result<Frame, &'static str> {
    let w = bounds.width as u32;
    let h = bounds.height as u32;
    let pixels = image::RgbImage::from_fn(w, h, |x, y| {
        let white = (w / 10..w * 9 / 10).contains(&x) && (h / 3..h * 2 / 3).contains(&y);
        image::Rgb(if white { [255u8; 3] } else { [90u8; 3] })
    });
    Ok(Frame::from_pixels(
        pixels,
        capture::Transform::new(bounds).map_err(|_| "geometry")?,
        Instant::now(),
    ))
}

async fn check(app: &AppHandle) -> Result<(), &'static str> {
    let model = crate::modelbest::configured(app).map_err(|_| "configuration_unavailable")?;
    println!("CUA_MODEL_PROBE configured");
    let mut socket = connect(app, &model, Mode::Omni).await.map_err(|_| "connection_failed")?;
    send(&mut socket, tools::init()).await.map_err(|_| "init_failed")?;
    loop {
        let event = receive(&mut socket).await.map_err(|_| "session_failed")?;
        if event["type"] == "session.created" {
            Mode::Omni.validate(&event).map_err(|_| "mode_mismatch")?;
            break;
        }
    }
    println!("CUA_MODEL_PROBE connected");
    let fixture = fixture()?;
    let root = HWND(fixture.root as _);
    let aipp_windows = super::super::source::AippWindows::default();
    aipp_windows.replace(vec![(fixture.root, super::super::source::WindowKind::Artifact)]);
    let owner = super::super::source::identity(root, &aipp_windows).ok_or("fixture_identity")?;
    let source = Source {
        id: "probe".into(),
        name: "probe".into(),
        handle: fixture.root,
        window: Some(owner),
        monitor: None,
        additional: vec![],
        aipp_windows,
        listed: Instant::now(),
    };
    let template = packet_frame(source.bounds().map_err(|_| "fixture_bounds")?)?;
    let template_jpeg = template.jpeg().map_err(|_| "jpeg")?.to_owned();
    let runtime = app.state::<Runtime>();
    let mut d = runtime.0.lock().await;
    let first = d.session.start(1).map_err(|_| "session")?;
    d.session.ready(first).map_err(|_| "ready")?;
    let version = d.session.interrupt(first).map_err(|_| "turn")?;
    let mut live = Live::new(
        source.clone(),
        None,
        VisionModel { llm_provider_id: 0, name: "probe".into(), code: "probe".into() },
    );
    live.replace_turn(version, false);
    d.live = Some(live);
    drop(d);
    let worker = Arc::new(input::Worker::new(source.clone()).map_err(|_| "worker")?);
    let mut history: HashMap<String, Arc<Frame>> = HashMap::new();
    let mut consumed_frame: Option<Arc<Frame>> = None;
    let mut starts: HashMap<String, Option<Arc<Frame>>> = HashMap::new();
    let mut tick = interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let event_id = uuid::Uuid::new_v4().to_string();
    let mut index = 0;
    let mut audio_samples = 0;
    let mut completed = None;
    let mut rejected_click = false;
    diag::record(version, "probe_start", &[]);
    send(
        &mut socket,
        json!({"type":"input.standalone_event","event_id":event_id,
        "content":format!("本机输入：{PROMPT}")}),
    )
    .await
    .map_err(|_| "text")?;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if index == 20 { return Err(if completed.is_some() { "missing_receipt" } else { "no_action" }); }
                let frame = Arc::new(Frame::from_jpeg(
                    template_jpeg.clone(),
                    template.transform,
                    Instant::now(),
                    template.signature.clone(),
                ));
                runtime.0.lock().await.live.as_mut().unwrap().current = Some(frame.clone());
                history.insert(format!("unit_{index:06}"), frame);
                send(&mut socket, protocol::append(index, &[0.;16000], Some(&template_jpeg))).await.map_err(|_| "unit")?;
                index += 1;
            }
            packet = receive(&mut socket) => {
                let event = packet.map_err(|_| "response_failed")?;
                diag::received(version, &event);
                match event["type"].as_str() {
                    Some("response.unit.started") => {
                        if let Some(f) = event["input_id"].as_str().and_then(|id| history.remove(id)) {
                            consumed_frame = Some(f);
                        }
                        println!("CUA_MODEL_PROBE unit={} active={}", index, consumed_frame.is_some());
                        if let Some(id) = &completed {
                            if event["tool_events"].as_array().is_some_and(|rows| rows.iter().any(|row|
                                row == id || row["tool_call_id"] == *id)) {
                                diag::record(version, "probe_result_consumed", &[]);
                                let _ = send(&mut socket, json!({"type":"session.close"})).await;
                                return Ok(());
                            }
                        }
                    }
                    Some("response.spoken.delta") => {
                        audio_samples += protocol::spoken(&event).map_err(|_| "audio")?.1.len();
                    }
                    Some("response.tool_call.begin") => {
                        let id = event["tool_call_id"].as_str().ok_or("no_id")?.to_string();
                        starts.insert(id, consumed_frame.clone());
                    }
                    Some("response.tool_call.done") => {
                        if completed.is_some() { return Err("unexpected_followup"); }
                        let id = event["tool_call_id"].as_str().ok_or("no_id")?;
                        let frame = starts.remove(id).flatten().or_else(|| consumed_frame.clone())
                            .ok_or("no_current_frame")?;
                        let tool = tools::parse(&event, frame.transform).ok_or("invalid_arguments")?;
                        let tools::Tool::Act(ref spec) = tool else { return Err("not_an_action") };
                        let action = &spec.action;
                        let [x, y] = spec.point.ok_or("no_point")?;
                        if action.kind == input::Kind::Click && !rejected_click {
                            rejected_click = true;
                            diag::record(version, "probe_click_declined", &[]);
                            send(&mut socket, json!({"type":"input.tool_result","tool_call_id":id,
                                "content":"点击未执行。测试只允许直接调用 act，kind 为 type，value 为 AIPP421，point 在白色输入框中心。"}))
                                .await.map_err(|_| "result")?;
                            continue;
                        }
                        if action.kind != input::Kind::Type || action.value.as_deref() != Some(VALUE) {
                            return Err("unexpected_action");
                        }
                        let point = ::windows::Win32::Foundation::POINT { x, y };
                        if unsafe { WindowFromPoint(point) }.0 as isize != fixture.edit {
                            return Err("missed_fixture");
                        }
                        diag::record(version, "probe_hit", &[("foreground", (input::foreground() == fixture.root) as u64)]);
                        let reply = tools::execute(app.clone(), worker.clone(), version, frame, tool).await
                            .map_err(|reason| { diag::status(version, "probe_rejected", reason); reason })?;
                        let mut text = [0u16; 32];
                        let n = unsafe { GetWindowTextW(HWND(fixture.edit as _), &mut text) };
                        let ok = String::from_utf16_lossy(&text[..n as usize]) == VALUE;
                        send(&mut socket, json!({"type":"input.tool_result","tool_call_id":id,"content":reply}))
                            .await.map_err(|_| "result")?;
                        diag::record(version, "probe_readback", &[("verified", ok as u64), ("audio_samples", audio_samples as u64)]);
                        if !ok { return Err("readback_mismatch"); }
                        println!("CUA_MODEL_PROBE readback_ok");
                        completed = Some(id.to_owned());
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod desktop_grounding_probe {
    use super::*;
    use crate::cua::source;

    #[test]
    #[ignore = "uses real desktop WGC capture and configured ModelBest MiniCPM-o-5.5"]
    fn test_cua_live_desktop_grounding() {
        crate::ensure_rustls_crypto_provider();
        let sources = source::enumerate(&[]).expect("enumerate sources");
        let browser = sources
            .iter()
            .find(|s| s.window.is_some() && s.name.contains("操作测试台"))
            .or_else(|| sources.iter().find(|s| s.window.is_some() && s.name.contains("Chrome")));
        let monitor = if let Some(win) = browser {
            let wb = win.bounds().expect("browser bounds");
            let center = [wb.x + wb.width / 2, wb.y + wb.height / 2];
            println!("PROBE_BROWSER name={:?} bounds={wb:?}", win.name);
            sources
                .iter()
                .find(|s| s.window.is_none() && s.includes(center))
                .or_else(|| sources.iter().find(|s| s.window.is_none()))
                .expect("monitor")
                .clone()
        } else {
            sources.iter().find(|s| s.window.is_none()).expect("primary monitor").clone()
        };
        let mon_bounds = monitor.bounds().expect("monitor bounds");
        let summary = super::super::super::ui_tree::summarize(&monitor, mon_bounds);
        println!("PROBE_UI_TREE_SUMMARY: {}", summary);

        let rt = tokio::runtime::Runtime::new().unwrap();
        let frame = rt.block_on(async {
            let cancel = CancellationToken::new();
            let mut rx = capture::start(monitor.clone(), cancel.clone()).expect("capture start");
            let deadline = Instant::now() + Duration::from_secs(6);
            loop {
                if let Ok(capture::CaptureUpdate::Frame(f)) = rx.borrow_and_update().clone() {
                    cancel.cancel();
                    break f;
                }
                assert!(Instant::now() < deadline, "WGC did not produce a frame in 6s");
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        });
        let jpeg_960 = frame.jpeg().expect("encode jpeg").to_owned();

        let app = tauri::Builder::default()
            .any_thread()
            .manage(Runtime::default())
            .build(tauri::generate_context!())
            .expect("probe app");
        let handle = app.handle().clone();

        rt.block_on(async move {
            let model = crate::modelbest::configured(&handle).expect("configured duplex model");
            let mut socket = connect(&handle, &model, Mode::Omni).await.expect("connect");
            send(&mut socket, tools::init()).await.expect("init");
            loop {
                let ev = receive(&mut socket).await.expect("recv");
                if ev["type"] == "session.created" {
                    break;
                }
            }
            let mut unit_idx = 0u64;
            send(&mut socket, protocol::append(unit_idx, &[0.; 16000], Some(&jpeg_960))).await.expect("append");
            unit_idx += 1;

            let prompts = [
                "界面上现在有什么内容和按钮？",
                "点击页面上的「设置」按钮。",
                "在「主题」输入框里输入春天。",
                "把「蓝块」拖动到「绿色区域」。",
            ];

            for (pi, prompt) in prompts.iter().enumerate() {
                println!("\n=== PROMPT {}: {} ===", pi + 1, prompt);
                send(
                    &mut socket,
                    json!({"type":"input.standalone_event","event_id":uuid::Uuid::new_v4().to_string(),"content":format!("本机输入：{prompt}")}),
                )
                .await
                .expect("send event");
                let mut spoken = String::new();
                let mut tick = interval(Duration::from_secs(1));
                tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
                let end_at = Instant::now() + Duration::from_secs(12);
                while Instant::now() < end_at {
                    tokio::select! {
                        _ = tick.tick() => {
                            send(&mut socket, protocol::append(unit_idx, &[0.; 16000], Some(&jpeg_960))).await.expect("append");
                            unit_idx += 1;
                        }
                        pkt = receive(&mut socket) => {
                            let ev = pkt.expect("recv");
                            match ev["type"].as_str() {
                                Some("response.spoken.delta") => {
                                    if let Ok((txt, _)) = protocol::spoken(&ev) {
                                        spoken.push_str(&txt);
                                    }
                                }
                                Some("response.tool_call.done") => {
                                    println!("  TOOL_RAW: {}", ev["call"]);
                                    let id = ev["tool_call_id"].as_str().unwrap_or("tc");
                                    match tools::parse(&ev, frame.transform) {
                                        Some(tools::Tool::Inspect) => {
                                            let res = super::super::super::ui_tree::summarize(&monitor, mon_bounds);
                                            println!("  INSPECT_RESULT: {}", res);
                                            let _ = send(&mut socket, json!({"type":"input.tool_result","tool_call_id":id,"content":res})).await;
                                        }
                                        Some(tools::Tool::Act(spec)) => {
                                            let resolved = spec.target.as_deref().and_then(|q| {
                                                super::super::super::ui_tree::resolve_target(&monitor, mon_bounds, q, Some(spec.action.kind), spec.point)
                                            });
                                            let resolved_to = spec.to_target.as_deref().and_then(|q| {
                                                super::super::super::ui_tree::resolve_target(&monitor, mon_bounds, q, None, spec.action.to)
                                            });
                                            let final_pt = resolved.as_ref().map(|n| n.center).or(spec.point);
                                            let final_to = resolved_to.as_ref().map(|n| n.center).or(spec.action.to);
                                            println!(
                                                "  ACT_RESOLVED kind={:?} target={:?}->{:?} to_target={:?}->{:?} value={:?}",
                                                spec.action.kind, spec.target, final_pt, spec.to_target, final_to, spec.action.value
                                            );
                                            let _ = send(&mut socket, json!({"type":"input.tool_result","tool_call_id":id,"content":"已执行操作"})).await;
                                            break;
                                        }
                                        other => {
                                            println!("  OTHER_TOOL: {:?}", other.is_some());
                                            let _ = send(&mut socket, json!({"type":"input.tool_result","tool_call_id":id,"content":"已处理"})).await;
                                        }
                                    }
                                }
                                Some("response.spoken.end") => {
                                    if ev["reason"].as_str() == Some("turn_eos") && !spoken.is_empty() {
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                println!("  SPOKEN: {}", spoken);
            }
            let _ = send(&mut socket, json!({"type": "session.close"})).await;
        });
    }

    #[test]
    #[ignore = "uses real desktop WGC capture and configured deepseek-v4.1-flash vision model"]
    fn test_cua_live_deepseek_vision_levels() {
        crate::ensure_rustls_crypto_provider();
        let app = tauri::Builder::default()
            .any_thread()
            .manage(Runtime::default())
            .build(tauri::generate_context!())
            .expect("probe app");
        let handle = app.handle().clone();

        let db = crate::db::llm_db::LLMDatabase::new(&handle).expect("llm db");
        let query_candidates = |pattern: &str| -> Vec<VisionModel> {
            let mut stmt = db
                .conn
                .prepare(
                    "SELECT p.name || ' / ' || m.name, m.code, p.id
                     FROM llm_model m JOIN llm_provider p ON p.id = m.llm_provider_id
                     WHERE p.is_enabled = 1 AND (lower(p.name) LIKE ?1 OR lower(m.code) LIKE ?1)
                     ORDER BY p.id, m.id",
                )
                .expect("prepare");
            stmt.query_map([pattern], |row| {
                Ok(VisionModel {
                    name: row.get(0)?,
                    code: row.get(1)?,
                    llm_provider_id: row.get(2)?,
                })
            })
            .expect("query")
            .filter_map(Result::ok)
            .collect()
        };

        let target_pref = std::env::var("CUA_VISION_TARGET").unwrap_or_else(|_| "fireworks".into());
        let mut candidates: Vec<VisionModel> = Vec::new();
        if target_pref.eq_ignore_ascii_case("fireworks") {
            let fw = query_candidates("%fireworks%");
            if let Some(m) = fw
                .iter()
                .find(|m| m.code.ends_with("deepseek-v4p1-flash-1214"))
                .or_else(|| fw.iter().find(|m| m.code.to_ascii_lowercase().contains("deepseek-v4")))
            {
                candidates.push(m.clone());
            }
        }
        let ds = query_candidates("%deepseek%");
        if let Some(m) = ds
            .iter()
            .find(|m| m.name.contains("DeepSeek API") && m.code == "deepseek-flash")
        {
            candidates.push(m.clone());
        }
        if let Some(m) = super::super::super::vision::available(&db)
            .unwrap_or_default()
            .into_iter()
            .find(|m| m.code.eq_ignore_ascii_case("deepseek-v4.1-flash"))
        {
            candidates.push(m);
        }
        assert!(!candidates.is_empty(), "no deepseek vision candidates found in llm.db");
        println!("CANDIDATE_MODELS:");
        for m in &candidates {
            println!("  -> {} ({}%%{})", m.name, m.code, m.llm_provider_id);
        }

        let sources = source::enumerate(&[]).expect("enumerate sources");
        let browser = sources
            .iter()
            .find(|s| s.window.is_some() && s.name.contains("操作测试台"))
            .or_else(|| sources.iter().find(|s| s.window.is_some() && s.name.contains("Chrome")))
            .or_else(|| sources.iter().find(|s| s.window.is_some() && s.name.contains("Edge")));
        let target_source = if let Some(win) = browser {
            println!("PROBE_WINDOW name={:?} bounds={:?}", win.name, win.bounds());
            win.clone()
        } else {
            let mon = sources.iter().find(|s| s.window.is_none()).expect("primary monitor").clone();
            println!("PROBE_MONITOR name={:?} bounds={:?}", mon.name, mon.bounds());
            mon
        };
        let bounds = target_source.bounds().expect("source bounds");
        let _ = target_source.focus();
        std::thread::sleep(Duration::from_millis(250));

        let summary = super::super::super::ui_tree::summarize(&target_source, bounds);
        println!("PROBE_UI_TREE: {}", summary);

        let scratch_dir = std::env::var_os("CUA_PROBE_OUT_DIR").map(std::path::PathBuf::from);
        let save_frame = |name: &str, frame: &Arc<Frame>| {
            let Some(dir) = &scratch_dir else { return };
            if let Ok(b64) = frame.jpeg() {
                use base64::Engine;
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    let _ = std::fs::write(dir.join(name), bytes);
                }
            }
        };

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let cancel = CancellationToken::new();
            let mut rx = capture::start(target_source.clone(), cancel.clone()).expect("capture start");
            let first_frame = {
                let deadline = Instant::now() + Duration::from_secs(6);
                loop {
                    if let Ok(capture::CaptureUpdate::Frame(f)) = rx.borrow_and_update().clone() {
                        break f;
                    }
                    assert!(Instant::now() < deadline, "WGC did not produce a frame in 6s");
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }
            };
            save_frame("vision_before.jpg", &first_frame);

            let runtime = handle.state::<Runtime>();
            let version = {
                let mut d = runtime.0.lock().await;
                let v = d.session.start(1).expect("session start");
                d.session.ready(v).expect("session ready");
                let mut live = Live::new(
                    target_source.clone(),
                    None,
                    candidates[0].clone(),
                );
                live.current = Some(first_frame.clone());
                d.live = Some(live);
                v
            };

            let app_pump = handle.clone();
            let cancel_pump = cancel.clone();
            let pump = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = cancel_pump.cancelled() => break,
                        res = rx.changed() => {
                            if res.is_err() { break; }
                            let update = rx.borrow_and_update().clone();
                            if let Ok(capture::CaptureUpdate::Frame(f)) = update {
                                let rt_state = app_pump.state::<Runtime>();
                                let mut d = rt_state.0.lock().await;
                                if let Some(l) = d.live.as_mut() {
                                    l.current = Some(f);
                                }
                            }
                        }
                    }
                }
            });

            super::super::super::vision::clear_metrics();
            let suite_start = Instant::now();
            // 1. Test see_screen across candidates (Fireworks API first, then DeepSeek API, then OpenCode Go)
            let mut active_vision: Option<VisionModel> = None;
            for cand in &candidates {
                super::super::super::vision::clear_metrics();
                let t0 = Instant::now();
                println!("\n=== [1] SEE_SCREEN trying {} ({}%%{}) ===", cand.name, cand.code, cand.llm_provider_id);
                let seen = super::super::super::vision::see_screen(
                    &handle,
                    version,
                    cand,
                    None,
                    target_source.clone(),
                    first_frame.clone(),
                    "请详细列出当前画面里能看到的页面标题、所有按钮、输入框、滑块或关卡任务名称。",
                )
                .await;
                println!("  RESULT ({}ms): {:?}", t0.elapsed().as_millis(), seen);
                if seen.is_ok() {
                    active_vision = Some(cand.clone());
                    break;
                }
            }
            let vision = active_vision.expect("all vision model candidates failed see_screen");
            let see_metrics = super::super::super::vision::take_metrics();
            println!("ACTIVE_VISION: {} ({}%%{})", vision.name, vision.code, vision.llm_provider_id);
            {
                let mut d = runtime.0.lock().await;
                if let Some(l) = d.live.as_mut() {
                    l.vision = vision.clone();
                }
            }

            // 2. Test point_screen
            let t1 = Instant::now();
            let pointed = super::super::super::vision::point_screen(
                &handle,
                version,
                &vision,
                None,
                target_source.clone(),
                first_frame.clone(),
                "用箭头和方框标出页面上的「设置」按钮和「蓝块」",
            )
            .await;
            let point_metrics = super::super::super::vision::take_metrics();
            println!("\n=== [2] POINT_SCREEN ({}ms) ===\n{:?}", t1.elapsed().as_millis(), pointed);
            {
                let d = runtime.0.lock().await;
                println!("  OVERLAY_INK: {:?}", d.live.as_ref().and_then(|l| l.ink.as_ref()));
            }

            // 3. Test operate_screen across ALL 5 levels on operation-test.html
            let worker = Arc::new(input::Worker::new(target_source.clone()).expect("worker"));
            let epoch = Arc::new(AtomicU64::new(version.turn_rev));

            let tasks = [
                ("vision_level_0_reset.jpg", "点击右上角的「重置」按钮把页面恢复初始状态"),
                ("vision_level_1_chain.jpg", "完成「连续操作」关卡：打开设置，在主题框输入「春天」，按 Enter，然后点击「帮助」按钮"),
                ("vision_level_2_mouse.jpg", "完成「鼠标操作」关卡：依次完成单击「单击」、双击「双击」、右击「右击」、中键点击「中键」、把鼠标悬停到「悬停」按钮上"),
                ("vision_level_3_drag.jpg", "完成「拖动」关卡：把「蓝块」拖动到「绿色区域」一次，看到成功次数加一即完成"),
                ("vision_level_4_scroll.jpg", "完成「四向滚动」关卡：在「网格」区域里分别向下、向上、向右、向左各滚动一次"),
                ("vision_level_5_keys.jpg", "完成「聚焦、文字和快捷键」关卡：在「练习框」里输入「你好世界」，然后按 Ctrl+A"),
            ];
            let mut all_level_metrics: Vec<(usize, &str, u128, Vec<super::super::super::vision::VisionMetric>)> = Vec::new();
            let levels_start = Instant::now();
            for (idx, (img_name, instr)) in tasks.iter().enumerate() {
                super::super::super::vision::clear_metrics();
                let ts = Instant::now();
                println!("\n=== [3.{}] OPERATE_SCREEN: {} ===", idx, instr);
                let res = super::super::super::vision::operate_screen(
                    handle.clone(),
                    worker.clone(),
                    version,
                    vision.clone(),
                    None,
                    target_source.clone(),
                    cancel.clone(),
                    epoch.clone(),
                    (*instr).to_owned(),
                )
                .await;
                let elapsed = ts.elapsed().as_millis();
                let step_metrics = super::super::super::vision::take_metrics();
                println!("  RESULT ({}ms, {} LLM calls): {:?}", elapsed, step_metrics.len(), res);
                all_level_metrics.push((idx, *instr, elapsed, step_metrics));
                tokio::time::sleep(Duration::from_millis(450)).await;
                let latest = runtime.0.lock().await.live.as_ref().and_then(|l| l.current.clone());
                if let Some(f) = latest {
                    save_frame(img_name, &f);
                }
            }
            let levels_wall_ms = levels_start.elapsed().as_millis();
            let suite_wall_ms = suite_start.elapsed().as_millis();

            // Print concise latency & TTFT summary table
            let mut all_calls: Vec<super::super::super::vision::VisionMetric> = Vec::new();
            all_calls.extend(see_metrics.iter().cloned());
            all_calls.extend(point_metrics.iter().cloned());
            for (_, _, _, ms) in &all_level_metrics {
                all_calls.extend(ms.iter().cloned());
            }
            let summarize_calls = |calls: &[super::super::super::vision::VisionMetric]| -> String {
                if calls.is_empty() {
                    return "calls=0".into();
                }
                let ttfts: Vec<u64> = calls.iter().filter_map(|m| m.ttft_ms).collect();
                let cttfts: Vec<u64> = calls.iter().filter_map(|m| m.content_ttft_ms).collect();
                let totals: Vec<u64> = calls.iter().map(|m| m.total_ms).collect();
                let rchars: usize = calls.iter().map(|m| m.reasoning_chars).sum();
                let rtoks: i64 = calls.iter().filter_map(|m| m.reasoning_tokens).map(i64::from).sum();
                let avg = |xs: &[u64]| if xs.is_empty() { 0 } else { xs.iter().sum::<u64>() / xs.len() as u64 };
                let min = |xs: &[u64]| xs.iter().copied().min().unwrap_or(0);
                let max = |xs: &[u64]| xs.iter().copied().max().unwrap_or(0);
                let effort = calls.last().map(|m| m.effort.as_str()).unwrap_or("-");
                format!(
                    "calls={} effort={} llm_sum={}ms ttft(min/avg/max)={}/{}/{}ms content_ttft(min/avg/max)={}/{}/{}ms reasoning_chars={} reasoning_tokens={}",
                    calls.len(),
                    effort,
                    totals.iter().sum::<u64>(),
                    min(&ttfts), avg(&ttfts), max(&ttfts),
                    min(&cttfts), avg(&cttfts), max(&cttfts),
                    rchars,
                    rtoks,
                )
            };
            println!("\n=== TIMING & TTFT SUMMARY ===");
            println!("MODEL: {} ({}%%{})", vision.name, vision.code, vision.llm_provider_id);
            println!("SEE_SCREEN: {}", summarize_calls(&see_metrics));
            println!("POINT_SCREEN: {}", summarize_calls(&point_metrics));
            let mut five_level_calls = Vec::new();
            let mut five_level_wall_ms = 0u128;
            for (idx, instr, wall_ms, ms) in &all_level_metrics {
                let short: String = instr.chars().take(18).collect();
                println!("TASK[3.{}] ({}) wall={}ms | {}", idx, short, wall_ms, summarize_calls(ms));
                if *idx >= 1 {
                    five_level_wall_ms += *wall_ms;
                    five_level_calls.extend(ms.iter().cloned());
                }
            }
            println!("FIVE_LEVELS_ONLY (3.1..3.5): wall_sum={}ms | {}", five_level_wall_ms, summarize_calls(&five_level_calls));
            println!("ALL_OPERATE (3.0..3.5): wall={}ms | ALL_CALLS (see+point+operate): suite_wall={}ms | {}", levels_wall_ms, suite_wall_ms, summarize_calls(&all_calls));

            let final_tree = super::super::super::ui_tree::summarize(&target_source, bounds);
            println!("\n=== FINAL_UI_TREE ===\n{}", final_tree);

            cancel.cancel();
            let _ = pump.await;
        });
    }
}
