use super::*;
use std::sync::atomic::Ordering;
use crate::cua::{
    capture::Transform,
    input::{Action, Kind},
    source::Bounds,
    tools::Tool,
};

fn frame() -> Arc<Frame> {
    Arc::new(Frame::from_jpeg(
        String::new(),
        Transform::new(Bounds { x: -1920, y: 0, width: 1920, height: 1080 }).unwrap(),
        Instant::now(),
        vec![0; 80],
    ))
}

fn version() -> Version {
    Version { session_id: 7, scope_epoch: 2, turn_rev: 4 }
}

#[test]
fn test_cua_speech_tolerates_background_and_requires_sustained_barge_in() {
    let mut detector = SpeechDetector::default();
    for _ in 0..3 {
        assert!(!detector.update(0.10, false));
    }
    assert!(detector.update(0.10, false));
    // Debounce window prevents rapid re-triggering
    assert!(!detector.update(0.10, false));
    // During playback/tail-hold, background/echo levels stay ignored
    for _ in 0..30 {
        assert!(!detector.update(0.22, true));
    }
    // Single loud click is ignored
    assert!(!detector.update(0.7, true));
    assert!(!detector.update(0.01, true));
    // Sustained near-end speech triggers barge-in
    for _ in 0..4 {
        assert!(!detector.update(0.38, true));
    }
    assert!(detector.update(0.38, true));
}

#[test]
fn test_cua_forgiving_tool_parser_accepts_floats_circle_and_clamps_edges() {
    let map = frame().transform;
    // Accepts 0..1000 normalized float coordinates, extra fields, "circle" alias, and overhanging box edges
    let args = json!({
        "primary": [500.0, 500.0],
        "caption": "这里",
        "extra_model_field": true,
        "shapes": [
            {"kind": "rect", "rect": [100.0, 100.0, 200.0, 300.0]},
            {"kind": "circle", "rect": [900, 900, 200, 200], "caption": null}
        ]
    });
    let Tool::Point(spec) = tools::parse(&tool("annotate", json!(args.to_string())), map).unwrap() else {
        panic!()
    };
    assert_eq!(spec.primary, Some([-960, 540]));
    assert_eq!(spec.shapes.len(), 2);
    assert_eq!(spec.shapes[1].kind, "ellipse");

    // Accepts clear_annotations and inspect_ui even with extra/null arguments
    assert!(matches!(tools::parse(&tool("inspect_ui", json!({})), map), Some(Tool::Inspect)));
    assert!(matches!(tools::parse(&tool("clear_annotations", json!({"reason": "done"})), map), Some(Tool::Clear)));
    assert!(matches!(tools::parse(&tool("clear_annotations", Value::Null), map), Some(Tool::Clear)));

    // Accepts act with 0..1000 normalized coordinates OR semantic target name
    let mut call = tool("act", json!({"kind": "click", "target": "设置", "point": [500.0, 500.0], "value": "", "note": "ok"}));
    call["call"]["id"] = json!("tc1");
    let Some(Tool::Act(spec)) = tools::parse(&call, map) else { panic!() };
    assert_eq!(spec.point, Some([-960, 540]));
    assert_eq!(spec.target.as_deref(), Some("设置"));
    assert!(spec.action.value.is_none());

    // Accepts target-only drag without coordinates
    let drag_call = tool("act", json!({"kind": "drag", "target": "蓝块", "to_target": "绿色区域"}));
    let Some(Tool::Act(drag_spec)) = tools::parse(&drag_call, map) else { panic!() };
    assert_eq!(drag_spec.target.as_deref(), Some("蓝块"));
    assert_eq!(drag_spec.to_target.as_deref(), Some("绿色区域"));

    // Rejects unknown tool names and delta events
    let mut partial = tool("clear_annotations", json!({}));
    partial["type"] = json!("response.tool_call.delta");
    assert!(tools::parse(&partial, map).is_none());
    assert!(tools::parse(&tool("run_command", json!({})), map).is_none());
}

fn tool(name: &str, args: Value) -> Value {
    json!({"type":"response.tool_call.done","tool_call_id":"tc","call":{"name":name,"arguments":args}})
}

#[test]
fn test_cua_action_blocks_high_risk_only_and_allows_normal_ui_labels() {
    let mut action = Action { kind: Kind::Click, target_id: "one".into(), value: None, to: None };
    for ok_label in ["帮助", "确认", "删除", "允许", "发送", "定时发送", "Confirm", "Delete"] {
        assert!(input::permitted(&action, ok_label), "expected {ok_label} to be permitted");
    }
    for blocked in ["支付", "付款", "转账", "永久删除", "密码", "验证码", "下单", "搜索并支付", "Checkout", "Password"] {
        assert!(!input::permitted(&action, blocked), "expected {blocked} to be blocked");
    }
    action.kind = Kind::Type;
    action.value = Some("明天".into());
    assert!(input::permitted(&action, "搜索"));
    assert!(!input::permitted(&action, "密码"));
    action.value = Some("明天\r\n".into());
    assert!(!input::permitted(&action, "搜索"));
}

#[test]
fn test_cua_ticket_remains_valid_until_replacement_or_end() {
    let ticket = input::Ticket {
        foreground_allowed: Arc::default(),
        cancel: CancellationToken::new(),
        epoch: Arc::new(AtomicU64::new(4)),
        version: version(),
        deadline: Instant::now() + Duration::from_secs(1),
        bounds: frame().transform.bounds,
    };
    assert!(ticket.valid());
    ticket.epoch.store(5, Ordering::SeqCst);
    assert!(!ticket.valid());
    ticket.cancel.cancel();
    assert!(!input::Ticket { version: Version { turn_rev: 5, ..version() }, ..ticket }.valid());
}

#[test]
fn test_cua_soft_barge_in_keeps_events_while_explicit_interrupt_clears_all() {
    let source = Source {
        id: "fixture".into(),
        name: "isolated".into(),
        handle: 0,
        additional: vec![],
        aipp_windows: Default::default(),
        window: None,
        monitor: Some(frame().transform.bounds),
        listed: Instant::now(),
    };
    let mut live = Live::new(
        source,
        None,
        VisionModel { llm_provider_id: 5, name: "vision".into(), code: "deepseek-vl".into() },
    );
    live.queries.push_back(VoiceTool::See("帮助".into()));
    live.ink = Some(json!({"caption":"旧标记"}));
    live.message = "正在说".into();
    let (audio, _sender, _) = Audio::fixture();
    audio.play(vec![0.1; 400]);
    live.audio = Some(Arc::new(audio));
    assert!(live.audio.as_ref().unwrap().playing());

    // Soft barge-in silences playback & spoken text without changing the instruction version,
    // without wiping pending events or ink.
    live.barge_in_playback();
    assert!(!live.audio.as_ref().unwrap().playing());
    assert!(live.message.is_empty());
    assert_eq!(live.epoch.load(Ordering::SeqCst), 0);
    assert!(!live.queries.is_empty());
    assert!(live.ink.is_some());

    // Explicit interrupt clears everything and increments epoch again
    live.replace_turn(version(), false);
    assert_eq!(live.epoch.load(Ordering::SeqCst), version().turn_rev);
    assert!(live.ink.is_none());
    assert!(live.queries.is_empty());
}

#[test]
fn test_cua_sequence_serializes_in_flight_without_deadlocking_on_failure() {
    let mut seq = tools::Sequence::default();
    assert!(seq.reserve());
    assert!(!seq.reserve());
    // Failure releases the lock without incrementing steps or deadlocking future retries
    seq.finish(false);
    assert_eq!(seq.steps, 0);
    assert!(seq.reserve());
    seq.finish(true);
    assert_eq!(seq.steps, 1);
    assert!(seq.reserve());
}

#[test]
fn test_cua_many_labels_and_every_action_in_the_model_contract() {
    let map = frame().transform;
    let args = json!({"primary":[120,80],"caption":"填写","shapes":[
        {"kind":"ellipse","caption":"收件人","rect":[80,60,50,20]},
        {"kind":"rect","caption":"附件","rect":[100,100,50,20]}]});
    let Some(Tool::Point(spec)) = tools::parse(&tool("annotate", args), map) else { panic!() };
    assert_eq!(spec.shapes[0].caption, "收件人");
    assert_eq!(spec.shapes[1].caption, "附件");
    let schema = tools::init();
    let actions =
        &schema["payload"]["system"]["tools"][3]["function"]["parameters"]["properties"]["kind"]["enum"];
    let supported = [
        "click",
        "double_click",
        "right_click",
        "middle_click",
        "move",
        "drag",
        "scroll_up",
        "scroll_down",
        "scroll_left",
        "scroll_right",
        "type",
        "key",
        "focus",
    ];
    assert_eq!(actions, &json!(supported));
    for kind in supported {
        let mut args = json!({"kind":kind,"point":[250,250]});
        match kind {
            "type" => args["value"] = json!("产品方案"),
            "key" => args["value"] = json!("Ctrl+A"),
            "drag" => args["to"] = json!([500, 500]),
            _ => {}
        }
        let Some(Tool::Act(spec)) = tools::parse(&tool("act", args), map) else { panic!("{}", kind) };
        assert_eq!(spec.point, Some([-1440, 270]));
        if kind == "drag" {
            assert_eq!(spec.action.to, Some([-960, 540]));
        }
    }
    let args = json!({"kind":"drag","point":[250,250],"to":[1001,12]});
    assert!(tools::parse(&tool("act", args), map).is_none());
}

#[test]
fn test_cua_audio_duplex_tools_and_vision_json_extraction() {
    let init = tools::audio_init();
    assert_eq!(init["payload"]["fc_duplex"], true);
    let names: Vec<_> = init["payload"]["system"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert_eq!(names, ["see_screen", "point_screen", "operate_screen", "clear_annotations"]);

    assert!(matches!(
        tools::parse_voice_tool(&tool("see_screen", json!({"question": "界面上有什么"}))),
        Some(VoiceTool::See(q)) if q == "界面上有什么"
    ));
    assert!(matches!(
        tools::parse_voice_tool(&tool("point_screen", json!({"instruction": "标出设置按钮"}))),
        Some(VoiceTool::Point(s)) if s == "标出设置按钮"
    ));
    assert!(matches!(
        tools::parse_voice_tool(&tool("operate_screen", json!({"instruction": "点击设置"}))),
        Some(VoiceTool::Operate(s)) if s == "点击设置"
    ));
    assert!(matches!(
        tools::parse_voice_tool(&tool("clear_annotations", json!({}))),
        Some(VoiceTool::Clear)
    ));

    // Vision JSON extractor strips <think> blocks and markdown code fences cleanly.
    let raw = "<think>我需要点击设置按钮</think>\n```json\n{\"done\": false, \"kind\": \"click\", \"target\": \"设置\"}\n```";
    let parsed = vision::extract_json(raw).unwrap();
    assert_eq!(parsed["kind"], "click");
    assert_eq!(parsed["target"], "设置");
}

fn active_desktop() -> Desktop {
    let mut d = Desktop::default();
    let v = d.session.start(1).unwrap();
    d.session.ready(v).unwrap();
    let source = Source {
        id: "fixture".into(), name: "isolated".into(), handle: 0, additional: vec![],
        aipp_windows: Default::default(), window: None, monitor: Some(frame().transform.bounds), listed: Instant::now(),
    };
    d.live = Some(Live::new(source,
        None,
        VisionModel { llm_provider_id: 1, name: "fixture".into(), code: "vision".into() }));
    d
}

fn start_share(with_model: bool) -> (Desktop, Version) {
    let mut d = Desktop::default();
    let mut live = active_desktop().live.unwrap();
    if with_model {
        live.model = Some(VoiceModel {
            name: "语音".into(), code: "whisper-1".into(), llm_provider_id: 7, transcription: true,
        });
    }
    let version = d.start(1, Some(live)).unwrap();
    d.session.ready(version).unwrap();
    (d, version)
}

#[test]
fn test_cua_auto_voice_only_for_new_share_with_selected_model() {
    let (mut d, v) = start_share(false);
    assert_eq!(d.state()["voiceStarting"], false);
    assert!(!d.session.voice);
    d.submit(v, "打开帮助").unwrap();

    let (mut d, v) = start_share(true);
    assert_eq!(d.state()["voiceStarting"], true);
    assert!(!d.session.voice);
    d.submit(v, "打开帮助").unwrap();
    let (audio, _, _) = Audio::fixture();
    assert!(d.finish_auto_start(v, Ok(audio)).is_some());
    assert!(d.session.voice);
    assert_eq!(d.state()["voiceStarting"], false);
    let current = d.session.version;
    d.session.set_voice(current, false).unwrap();
    assert!(d.finish_auto_start(v, Ok(Audio::fixture().0)).is_none());
    assert!(!d.session.voice);
    assert!(!d.live.as_ref().unwrap().fresh().voice_starting);
}

#[test]
fn test_cua_auto_voice_failure_keeps_text_and_ignores_replaced_session() {
    let (mut d, v) = start_share(true);
    assert!(d.finish_auto_start(v, Err("找不到默认麦克风".into())).is_none());
    assert!(!d.session.voice);
    assert_eq!(d.state()["voiceStarting"], false);
    assert!(d.state()["notice"].as_str().unwrap().contains("找不到默认麦克风"));
    d.submit(v, "打开帮助").unwrap();
    assert_eq!(d.state()["notice"], "");

    let (mut d, v) = start_share(true);
    let next = d.session.change_source(v).unwrap();
    d.live = Some(d.live.as_ref().unwrap().fresh());
    d.session.ready(next).unwrap();
    assert!(d.finish_auto_start(v, Ok(Audio::fixture().0)).is_none());
    assert!(!d.session.voice);
    assert_eq!(d.state()["voiceStarting"], false);
}

#[test]
fn test_cua_pause_correction_and_resume_preserve_pending_without_replay() {
    use crate::cua::commands::Control;
    let mut d = active_desktop();
    let first = d.session.version;
    d.submit(first, "往下翻两页").unwrap();
    let submitted = d.session.version;
    let live = d.live.as_mut().unwrap();
    let token = live.task.token.clone();
    live.task.running = true;
    live.task.ledger.pending = Some("滚动".into());
    live.task.progress = "已核实一条".into();
    d.submit(submitted, "做到哪了").unwrap();
    assert!(!token.is_cancelled());
    assert_eq!(d.session.version, submitted);
    d.control_task(submitted, Control::Pause).unwrap();
    assert!(token.is_cancelled());
    let paused = d.session.version;
    assert_eq!(paused.turn_rev, submitted.turn_rev + 1);
    assert!(d.submit(submitted, "点击搜索").is_err());
    d.control_task(paused, Control::Resume).unwrap();
    let live = d.live.as_ref().unwrap();
    assert_eq!(live.task.queued.as_deref(), Some("往下翻两页"));
    assert_eq!(live.task.ledger.pending.as_deref(), Some("滚动"));
    assert_eq!(live.epoch.load(Ordering::SeqCst), paused.turn_rev);
    let next = live.fresh();
    assert!(next.task.paused && next.task.queued.is_none());
    assert!(next.task.ledger.pending.is_some());
    assert!(next.task.foreground.load(Ordering::SeqCst));
    live.task.foreground.store(false, Ordering::SeqCst);
    assert!(!live.fresh().task.foreground.load(Ordering::SeqCst));
    d.submit(paused, "停止任务").unwrap();
    let live = d.live.as_ref().unwrap();
    assert!(live.task.goal.is_none() && live.task.queued.is_none());
    assert!(live.notice.contains("核对"));
}

#[test]
fn test_cua_negative_instruction_cannot_dispatch_a_click() {
    let mut d = active_desktop();
    d.submit(d.session.version, "不要点发送").unwrap();
    let live = d.live.as_ref().unwrap();
    assert!(live.task.queued.is_none());
    assert!(live.queries.is_empty() && live.task.paused);
    assert!(live.task.foreground.load(Ordering::SeqCst));

    let mut query = active_desktop();
    query.submit(query.session.version, "不要操作只告诉我这个是什么").unwrap();
    assert_eq!(query.live.as_ref().unwrap().task.queued.as_deref(), Some("不要操作只告诉我这个是什么"));

    // Compound instruction with a negation clause followed by an explicit action proceeds normally.
    let mut d2 = active_desktop();
    d2.submit(d2.session.version, "不要保存，直接关掉弹窗").unwrap();
    let live2 = d2.live.as_ref().unwrap();
    assert_eq!(live2.task.queued.as_deref(), Some("不要保存，直接关掉弹窗"));
    assert!(!live2.task.paused);
}

#[test]
fn test_cua_new_instruction_keeps_goal_and_cancels_stale_plan() {
    let mut d = active_desktop();
    d.submit(d.session.version, "把表格中未发货的订单整理出来").unwrap();
    let live = d.live.as_mut().unwrap();
    live.task.queued.take();
    live.task.running = true;
    let token = live.task.token.clone();
    d.submit(d.session.version, "改成只整理昨天的").unwrap();
    assert!(token.is_cancelled());
    let goal = d.live.as_ref().unwrap().task.queued.as_ref().unwrap();
    assert!(goal.contains("昨天") && goal.contains("未发货"));
}

#[test]
fn test_cua_late_transcription_after_close_or_reopen_is_ignored() {
    use crate::cua::speech::same_mic;
    let mut d = active_desktop();
    let v = d.session.version;
    let (audio, _, _) = Audio::fixture();
    let old = Arc::new(audio);
    let old_mic = Arc::downgrade(&old);
    d.live.as_mut().unwrap().audio = Some(old);
    d.session.set_voice(v, true).unwrap();
    assert!(same_mic(&d, v, &old_mic));
    d.session.set_voice(v, false).unwrap();
    assert!(!same_mic(&d, v, &old_mic));
    let (new_audio, _, _) = Audio::fixture();
    d.live.as_mut().unwrap().audio = Some(Arc::new(new_audio));
    d.session.set_voice(v, true).unwrap();
    assert!(!same_mic(&d, v, &old_mic));
}

#[test]
fn test_cua_drawing_projects_shapes_accumulates_and_invalidates_pending_on_clear() {
    let mut d = active_desktop();
    let map = frame().transform;
    let args = json!({"shapes":[
        {"kind":"ellipse","rect":[100,100,100,180],"fill":"#FFDD00"},
        {"kind":"path","points":[[120,200],[150,240],[180,200]],"color":"#333","width":4},
        {"kind":"text","points":[[500,500]],"text":"你好","size":26},
        {"kind":"arrow","points":[[500,500],[800,500]],"color":"url(invalid)"},
        {"kind":"polygon","points":[[100,100],[200,200],[100,300]]},
        {"kind":"polyline","points":[[100,100],[100,300]]},
        {"kind":"line","points":[[100,100],[100,300]]},
        {"kind":"line","points":[[100,100],[1200,300]]},
        {"kind":"path","points":[[100,100]]},
        {"kind":"text","points":[[200,200]],"text":"   "},
        {"kind":"script","points":[[10,10]]}
    ]});
    let Some(Tool::Point(spec)) = tools::parse(&tool("annotate", args), map) else { panic!() };
    let live = d.live.as_mut().unwrap();
    let shapes: Vec<_> = spec.shapes.into_iter().filter_map(|s| s.resolve(&live.source, map.bounds)).collect();
    assert_eq!(shapes.len(), 7);
    assert_eq!(shapes[0]["fill"], "#FFDD00");
    assert_eq!(shapes[1]["color"], "#333");
    assert_eq!(shapes[2]["points"], json!([[-960,540]]));
    assert!(shapes[3]["color"].is_null());
    let pending = live.drawing.pending.clone();
    live.drawing.append(shapes.clone()).unwrap();
    live.drawing.append(shapes).unwrap();
    assert_ne!(live.drawing.shapes[0]["targetId"], live.drawing.shapes[7]["targetId"]);
    assert_eq!(live.drawing.reference(map)[4][1], json!([500,500]));
    let points: Vec<_> = (0..512).map(|x| [x, x]).collect();
    let long = "注".repeat(500);
    let args = json!({"shapes":[{"kind":"path","points":points,"caption":long,"width":50,"opacity":0},
        {"kind":"text","points":[[1,1]],"text":long,"size":150,"color":"rgb(1 2 3)"}]});
    let mark: crate::cua::drawing::Mark = serde_json::from_value(args).unwrap();
    let more: Vec<_> = mark.project(map).shapes.into_iter().filter_map(|s| s.resolve(&live.source, map.bounds)).collect();
    assert_eq!(more[0]["points"].as_array().unwrap().len(), 512);
    assert_eq!(more[0]["caption"], long);
    assert_eq!(more[0]["width"], 50.);
    assert_eq!(more[0]["opacity"], 0.);
    assert_eq!(more[1]["text"], long);
    assert_eq!(more[1]["size"], 150.);
    assert_eq!(more[1]["color"], "rgb(1 2 3)");
    live.drawing.append(vec![more[1].clone(); 120]).unwrap();
    let references = live.drawing.reference(map);
    assert_eq!(references.len(), 134);
    assert_eq!(references[0][4], long);
    assert!(live.drawing.append(vec![more[0].clone(); 300]).is_err());
    d.submit(d.session.version, "往下翻一页").unwrap();
    assert_eq!(d.live.as_ref().unwrap().drawing.shapes.len(), 134);
    assert_eq!(d.state()["hasAnnotations"], true);
    let v = d.session.version;
    let live = d.live.as_ref().unwrap();
    let mut next = live.fresh();
    next.drawing.align(map.bounds);
    next.drawing.align(Bounds { x: 10, y: 20, width: 960, height: 540 });
    assert_eq!(next.drawing.shapes[2]["points"], json!([[490,290]]));
    d.submit(v, "清空绘图").unwrap();
    let live = d.live.as_ref().unwrap();
    assert!(pending.is_cancelled());
    assert!(!live.drawing.pending.is_cancelled());
    assert!(live.queries.is_empty());
    assert!(live.task.queued.is_some());
    assert_eq!(d.state()["hasAnnotations"], false);
    assert!(live.drawing.shapes.is_empty());
}

#[test]
fn test_cua_ordinary_instructions_are_always_sent_verbatim_to_the_model() {
    for text in ["能打开网易云音乐吗？", "帮我打开我的网易云音乐", "怎么打开设置？", "画个圈",
        "在主题框写上春天", "点击搜索", "按回车", "输入「画一个笑脸」", "切换到右边屏幕"] {
        let mut d = active_desktop();
        d.submit(d.session.version, text).unwrap();
        let live = d.live.as_ref().unwrap();
        assert_eq!(live.task.queued.as_deref(), Some(text));
        assert!(live.queries.is_empty());
        assert_eq!(live.sequence.steps, 0);
    }
}

#[test]
fn test_cua_long_instructions_and_corrections_keep_original_context() {
    let mut d = active_desktop();
    let long = format!("从第一项开始整理{}", "产品信息".repeat(800));
    d.submit(d.session.version, &long).unwrap();
    d.live.as_mut().unwrap().task.running = true;
    d.submit(d.session.version, "改成只看上周的").unwrap();
    assert!(d.live.as_ref().unwrap().task.goal.as_ref().unwrap().contains(&long));
    let action = Action { kind: Kind::Type, target_id: String::new(), value: Some(long), to: None };
    assert!(crate::cua::input::valid_args(&action));
}

#[test]
fn test_cua_followup_before_dispatch_keeps_both_instructions() {
    let mut d = active_desktop();
    d.submit(d.session.version, "画一个圆").unwrap();
    d.submit(d.session.version, "再加一个绿色三角形").unwrap();
    let queued = d.live.as_ref().unwrap().task.queued.as_ref().unwrap();
    assert!(queued.contains("画一个圆") && queued.contains("再加一个绿色三角形"));
}

#[test]
fn test_cua_streamed_edits_preserve_order_style_and_pending_request() {
    use crate::cua::drawing::commands::{parse, Command};
    let map = frame().transform;
    let mut d = active_desktop();
    let live = d.live.as_mut().unwrap();
    let canvas = &mut live.drawing;
    let pending = canvas.pending.clone();
    let apply = |canvas: &mut crate::cua::drawing::Drawing, line: &str| {
        match parse(line, map).unwrap() {
            Command::Draw(spec) => {
                let shapes = spec.shapes.into_iter().filter_map(|s| s.resolve(&live.source, map.bounds)).collect();
                canvas.append(shapes).unwrap();
            }
            Command::Edit(edit) => canvas.edit(edit).unwrap(),
            _ => panic!(),
        }
    };
    apply(canvas, "circle 250 300 50 @face fill=#ff0");
    apply(canvas, r#"text 700 100 "标题 A" size=30"#);
    let rect = &canvas.shapes[0]["rect"];
    assert_eq!(rect[2], rect[3]);
    assert_eq!(canvas.shapes[1]["text"], "标题 A");
    assert_eq!(canvas.reference(map)[1][5], "face");
    apply(canvas, "style @face color=red width=6");
    assert_eq!(canvas.shapes[0]["color"], "red");
    assert_eq!(canvas.shapes[0]["fill"], "#ff0");
    apply(canvas, "stroke 200 300 250 360 300 300 @face color=blue");
    assert_eq!(canvas.shapes.len(), 2);
    assert_eq!(canvas.shapes[0]["kind"], "path");
    apply(canvas, "erase 680 90 100 70");
    assert_eq!(canvas.shapes.len(), 1);
    apply(canvas, "erase @face");
    assert!(canvas.shapes.is_empty());
    apply(canvas, "arrow 100 100 200 200");
    apply(canvas, "clear");
    assert!(canvas.shapes.is_empty() && !pending.is_cancelled());
    for line in ["press Enter", "click 10 20", "stroke 1 2 3", "clear @x", "text 1 2 \"未闭合",
        "box 10 10 40 40 color=url(file)", "style @face width=NaN"] {
        assert!(parse(line, map).is_none(), "{line}");
    }
}

#[test]
fn test_cua_switch_screen_invalidates_old_commands_and_waits_for_new_capture() {
    let mut d = active_desktop();
    d.session.set_voice(d.session.version, true).unwrap();
    d.submit(d.session.version, "到右边的屏幕打开网易云音乐").unwrap();
    let v = d.session.version;
    let live = d.live.as_mut().unwrap();
    let token = live.task.token.clone();
    live.current = Some(frame());
    let mut right = live.source.clone();
    right.id = "right".into();
    right.monitor = Some(Bounds { x: 0, y: 0, width: 2560, height: 1440 });
    live.screens = vec![live.source.clone(), right];
    assert!(d.switch_screen(v, 2, true, true).is_err());
    assert!(!token.is_cancelled());
    d.switch_screen(v, 1, true, true).unwrap();
    assert!(token.is_cancelled());
    assert!(d.session.voice);
    assert_eq!(d.session.version.scope_epoch, v.scope_epoch + 1);
    assert!(d.submit(v, "点一下").is_err());
    let live = d.live.as_ref().unwrap();
    assert_eq!(live.source.id, "right");
    assert_eq!(live.source.tiles().count(), 1);
    assert!(live.current.is_none());
    assert!(live.task.queued.as_deref().unwrap().contains("网易云音乐"));
    d.switch_screen(d.session.version, 0, true, true).unwrap();
    assert!(d.live.as_ref().unwrap().current.is_none());
    d.switch_screen(d.session.version, 1, true, true).unwrap();
    d.switch_screen(d.session.version, 0, false, false).unwrap();
    assert!(d.live.as_ref().unwrap().task.queued.is_none());
}

#[test]
fn test_cua_model_can_search_three_screens_without_a_screen_in_the_request() {
    let mut d = active_desktop();
    let goal = "找到网易云音乐的窗口";
    d.submit(d.session.version, goal).unwrap();
    let live = d.live.as_mut().unwrap();
    for i in 0..3 {
        let mut screen = live.source.clone();
        screen.id = format!("display-{i}");
        screen.monitor = Some(Bounds { x: i * 1920, y: 0, width: 1920, height: 1080 });
        live.screens.push(screen);
    }
    live.source = live.screens[1].clone();
    d.switch_screen(d.session.version, 0, true, true).unwrap();
    let live = d.live.as_ref().unwrap();
    assert!(live.screen_context().contains("尚未查看 [3]"));
    assert_eq!(live.task.queued.as_deref(), Some(goal));
    d.switch_screen(d.session.version, 2, true, true).unwrap();
    let live = d.live.as_ref().unwrap();
    assert_eq!(live.source.id, "display-2");
    assert!(live.screen_context().contains("本轮已看过全部屏幕"));
    assert_eq!(live.task.queued.as_deref(), Some(goal));
    assert!(d.switch_screen(d.session.version, 2, true, true).is_err());
    assert!(d.switch_screen(d.session.version, 3, true, true).is_err());
    d.switch_screen(d.session.version, 1, true, true).unwrap();
    assert_eq!(d.live.as_ref().unwrap().task.queued.as_deref(), Some(goal));
}

#[test]
fn test_cua_busy_feedback_follows_transcription_and_user_queries_only() {
    let mut d = active_desktop();
    let version = d.session.version;
    d.session.set_voice(version, true).unwrap();
    d.live.as_mut().unwrap().transcribing = true;
    assert_eq!(d.state()["transcribing"], true);
    d.submit(version, "打开设置").unwrap();
    assert_eq!(d.state()["transcribing"], false);
    assert_eq!(d.state()["taskRunning"], true);
    d.control_task(d.session.version, crate::cua::commands::Control::Stop).unwrap();
    assert_eq!(d.state()["taskRunning"], false);
    d.submit(d.session.version, "屏幕上有什么").unwrap();
    assert_eq!(d.state()["taskRunning"], true);
    assert_eq!(d.state()["queryRunning"], false);
    let live = d.live.as_mut().unwrap();
    live.observe.queries = 1;
    assert_eq!(d.state()["queryRunning"], true);
    d.live.as_mut().unwrap().observe.queries = 0;
    assert_eq!(d.state()["queryRunning"], false);
}

#[test]
fn test_cua_model_controls_answer_annotate_and_screen_transition() {
    use super::super::vision::{parse_dsl_line, DslCommand};
    assert_eq!(parse_dsl_line("answer 这是设置页"), Some(DslCommand::Answer("这是设置页".into())));
    assert_eq!(parse_dsl_line("annotate"), Some(DslCommand::Annotate));
    assert_eq!(parse_dsl_line("screen 2 continue"), Some(DslCommand::Screen { index: 1, resume: true }));
    assert_eq!(parse_dsl_line("screen 1"), Some(DslCommand::Screen { index: 0, resume: false }));
    for bad in ["screen 0", "screen 1 click 200 200", "screen -1", "annotate click"] {
        assert!(parse_dsl_line(bad).is_none());
    }
}

#[test]
#[ignore = "checks actual Windows display geometry without capturing images or sending input"]
fn test_cua_native_monitors_keep_toolbar_and_action_coordinates_on_one_screen() {
    let monitors: Vec<_> = super::super::source::enumerate(&[]).unwrap().into_iter()
        .filter(|s| s.window.is_none()).collect();
    assert!(!monitors.is_empty());
    let mut d = active_desktop();
    let ids: Vec<_> = monitors.iter().skip(1).map(|s| s.id.clone()).collect();
    let first = monitors[0].clone();
    let live = d.live.as_mut().unwrap();
    live.source = Source::choose(&monitors, &first.id, &ids).unwrap();
    live.select_monitors(first.clone());
    assert_eq!(live.source.id, first.id);
    for index in 0..monitors.len() {
        if d.live.as_ref().unwrap().screen_index() != Some(index) {
            d.switch_screen(d.session.version, index, false, false).unwrap();
        }
        let live = d.live.as_ref().unwrap();
        let bounds = live.source.bounds().unwrap();
        assert_eq!(live.source.overlay_regions().unwrap(), vec![bounds]);
        let work = live.source.work_area().unwrap();
        let viewport = super::super::geometry::Viewport {
            origin: [work.x, work.y], size: [work.width as u32, work.height as u32], scale: 1.0,
        };
        let [x, y, w, h] = viewport.bar(178.).unwrap();
        let center = [x + w / 2, y + h / 2];
        assert_eq!(live.screen_at(center), Some(index));
        let search = Transform::new(bounds).unwrap().norm_point([500.,985.]).unwrap();
        assert!(live.source.includes(search));
        assert_eq!(live.screen_at(search), Some(index));
        println!("screen {} bounds {:?} toolbar {:?} model point {:?}", index, bounds, center, search);
    }
}

#[test]
fn test_cua_follow_up_remembers_viewed_screens_without_carrying_over_input() {
    let mut d = active_desktop();
    let live = d.live.as_mut().unwrap();
    for i in 1..=3 {
        let mut screen = live.source.clone();
        screen.id = format!("display-{i}");
        live.screens.push(screen);
    }
    live.source = live.screens[0].clone();
    live.remember_exchange("这是什么", "管家窗口");
    d.switch_screen(d.session.version, 1, false, true).unwrap();
    d.live.as_mut().unwrap().remember_exchange("中间呢", "终端窗口");
    d.submit(d.session.version, "还有一个屏幕呢？").unwrap();
    let live = d.live.as_ref().unwrap();
    assert!(live.trail.visited.is_empty());
    assert!(live.screen_context().contains("其余尚未查看的屏幕 [3]"));
    d.switch_screen(d.session.version, 2, true, true).unwrap();
    let live = d.live.as_mut().unwrap();
    assert_eq!(live.exchanges[0].2, "管家窗口");
    assert_eq!(live.exchanges[1].0, 2);
    assert!(live.current.is_none() && live.task.last_point.is_none());
    assert_eq!(live.task.queued.as_deref(), Some("还有一个屏幕呢？"));
    for _ in 0..10 { live.remember_exchange("问", &"答".repeat(1000)); }
    assert_eq!(live.exchanges.len(), 8);
    assert_eq!(live.exchanges[0].2.chars().count(), 512);
    assert!(live.fresh().exchanges.is_empty());
}
