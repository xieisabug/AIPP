use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use tokio_tungstenite::tungstenite::protocol::Role;

#[test]
fn test_modelbest_duplex_catalog_and_selected_account() {
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn.execute("INSERT INTO llm_provider (id, name, api_type, description, is_official, is_enabled)
        VALUES (1,'A','modelbest','',0,1),(2,'B','modelbest','',0,1),(3,'C','modelbest','',0,0)", []).unwrap();
    let code = "MiniCPM-o-5.5";
    for provider in 1..=3 {
        db.add_llm_model("通话", provider, code, "", true, true, true).unwrap();
        db.add_llm_provider_config(provider, "api_key", "fixture", "", false).unwrap();
    }
    db.add_llm_model("对话", 1, "MiniCPM5-2B", "", true, true, true).unwrap();
    let list = crate::modelbest::available(&db).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "A / 通话");
    assert_eq!(db.get_filtered_models_for_select(0).unwrap()[0].1, "MiniCPM5-2B");
    assert_eq!(db.get_models_for_select_with_mode(true).unwrap().len(), 1);
    assert!(!crate::modelbest::is_duplex("openai_api", code));
    assert!(!crate::modelbest::is_duplex("modelbest", "MiniCPM-o-4.5-Realtime"));
    for invalid in ["", "MiniCPM5-2B%%1", "MiniCPM-o-5.5%%3", "MiniCPM-o-5.5%%9"] {
        assert!(crate::modelbest::resolve(&db, invalid).is_err());
    }
    let selected = crate::modelbest::resolve(&db, "MiniCPM-o-5.5%%2").unwrap();
    assert_eq!(selected.llm_provider_id, 2);
    assert_eq!(realtime_url(&selected, Mode::Omni, None).unwrap(),
        "wss://api.modelbest.cn/v1/realtime?model=MiniCPM-o-5.5&mode=omni");
    for bad in ["http://api.modelbest.cn", "https://api.modelbest.cn:8000", "https://api.modelbest.cn.evil.org"] {
        assert!(realtime_url(&selected, Mode::Omni, Some(bad)).is_err());
    }
    assert_eq!(crate::api::genai_client::provider_destination("modelbest", None).unwrap(), crate::modelbest::ENDPOINT);
    db.conn.execute("DELETE FROM llm_model WHERE llm_provider_id=2", []).unwrap();
    assert!(crate::modelbest::resolve(&db, &selected.value()).is_err());
}

#[test]
fn test_modelbest_handshake_partial_echo_and_explicit_mismatch() {
    let mut event = json!({"type":"session.created","session_id":"demo","session_config":{"mode":"omni"}});
    Mode::Omni.validate(&event).unwrap();
    event["session_config"]["generate_audio"] = json!(false);
    assert!(Mode::Omni.validate(&event).unwrap_err().contains("语音"));
    event["session_config"] = json!({"mode":"audio"});
    assert!(Mode::Omni.validate(&event).unwrap_err().contains("模式"));
    event["session_id"] = json!("");
    assert!(Mode::Omni.validate(&event).unwrap_err().contains("编号"));
}

#[test]
fn test_modelbest_audio_and_omni_units() {
    let mut samples = vec![0.; 16000];
    samples[0] = 0.5;
    let packet = protocol::append(2, &samples, None);
    assert!(packet["input"].get("video_frames").is_none());
    assert!(packet["input"].get("sample_rate").is_none());
    let audio = STANDARD.decode(packet["input"]["audio_base64"].as_str().unwrap()).unwrap();
    assert_eq!(audio.len(), 64000);
    assert_eq!(&audio[..4], &0.5f32.to_le_bytes());
    let frame = protocol::test_frame().unwrap();
    let omni = protocol::append(3, &[0.; 16000], Some(&frame));
    assert_ne!(packet["input"]["input_id"], omni["input"]["input_id"]);
    assert_eq!(omni["input"]["video_frames"], json!([frame]));
    let image = image::load_from_memory(&STANDARD.decode(&frame).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (640, 360));
}

#[test]
fn test_modelbest_tool_result_uses_final_call_once() {
    let mut tools = Tools::default();
    let mut event = json!({"type":"response.tool_call.done","tool_call_id":"tc1",
        "call":{"name":"get_local_time","arguments":"{}"}});
    let result = tools.result(&event).unwrap();
    assert_eq!(result["type"], "input.tool_result");
    assert_eq!(result["content"].as_str().unwrap().len(), 8);
    event["call"]["arguments"] = json!({"extra":1});
    assert_eq!(tools.result(&event).unwrap(), result);
    event["tool_call_id"] = json!("tc2");
    assert!(tools.result(&event).unwrap()["content"].as_str().unwrap().starts_with("未执行"));
    event["tool_call_id"] = json!("tc3");
    event["call"]["arguments"] = json!({});
    event["error"] = json!("sensitive model diagnostic");
    assert!(tools.result(&event).unwrap()["content"].as_str().unwrap().starts_with("未执行"));
    event["tool_call_id"] = Value::Null;
    assert!(tools.result(&event).is_err());
}

#[test]
fn test_modelbest_bad_config_and_redacted_failure() {
    let event = json!({"type":"session.created","session_id":"s","session_config":{"fc_duplex":false,"generate_audio":true}});
    assert!(Mode::Audio.validate(&event).is_err());
    let failure = protocol::failure(&json!({"type":"error","message":"sensitive","code":"queue_full"})).unwrap();
    assert!(!failure.contains("sensitive"));
    assert!(failure.contains("繁忙"));
    assert!(protocol::spoken(&json!({"sample_rate":24000,"audio":"AA=="})).is_err());
}

#[tokio::test]
async fn test_modelbest_websocket_init_queue_and_spoken_while_streaming() {
    let (client, server) = tokio::io::duplex(4096);
    let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let peer = async {
        let init = receive(&mut server).await.unwrap();
        assert_eq!(init["type"], "session.init");
        assert_eq!(init["payload"]["fc_duplex"], true);
        send(&mut server, json!({"type":"session.queue_done"})).await.unwrap();
        send(&mut server, json!({"type":"session.created","session_id":"s",
            "session_config":{"fc_duplex":true,"generate_audio":true,"mode":"audio"}})).await.unwrap();
        let unit = receive(&mut server).await.unwrap();
        assert_eq!(unit["type"], "input.append");
        send(&mut server, json!({"type":"response.spoken.delta","steps":[
            {"kind":"text","text":"你"},{"kind":"pending"},{"kind":"text","text":"好"}],
            "audio":STANDARD.encode(0.25f32.to_le_bytes()),"sample_rate":24000})).await.unwrap();
        assert_eq!(receive(&mut server).await.unwrap()["input"]["input_id"], "unit_000001");
    };
    let user = async {
        initialize(&mut client, Mode::Audio).await.unwrap();
        for i in 0..2 { send(&mut client, protocol::append(i, &[0.;16000], None)).await.unwrap(); }
        let (text, samples) = protocol::spoken(&receive(&mut client).await.unwrap()).unwrap();
        assert_eq!(text, "你好");
        assert_eq!(samples, vec![0.25]);
    };
    tokio::join!(peer, user);
}

#[tokio::test]
async fn test_modelbest_stream_preserves_cadence_and_filters_thoughts() {
    let (client, server) = tokio::io::duplex(4096);
    let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let (audio, _device, output) = Audio::fixture();
    let (prompt, prompts) = mpsc::channel(1);
    let (notify, mut messages) = mpsc::unbounded_channel();
    let session = stream(&mut client, audio, None, prompts, |v| notify.send(v).map_err(|_| "closed"));
    let peer = async {
        assert_eq!(messages.recv().await.unwrap()["kind"], "ready");
        prompt.send(()).await.unwrap();
        let external = receive(&mut server).await.unwrap();
        assert_eq!(external["type"], "input.standalone_event");
        let first = receive(&mut server).await.unwrap();
        let started = Instant::now();
        assert_eq!(first["input"]["audio_base64"], STANDARD.encode(vec![0; 64000]));
        send(&mut server, json!({"type":"response.think.delta","steps":[{"kind":"text","text":"private"}]})).await.unwrap();
        send(&mut server, json!({"type":"response.tool_call.done","tool_call_id":"tc",
            "call":{"name":"get_local_time","arguments":{}}})).await.unwrap();
        let result = receive(&mut server).await.unwrap();
        assert_eq!(result["type"], "input.tool_result");
        send(&mut server, json!({"type":"response.unit.started","tool_events":[{"tool_call_id":"tc"}],
            "standalone_events":[{"event_id":external["event_id"]}]})).await.unwrap();
        send(&mut server, json!({"type":"response.spoken.delta","sample_rate":24000,
            "audio":STANDARD.encode(0.25f32.to_le_bytes()),"steps":[{"kind":"text","text":"公开"}]})).await.unwrap();
        send(&mut server, json!({"type":"response.spoken.end","reason":"listen"})).await.unwrap();
        let second = receive(&mut server).await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(800));
        assert_eq!(second["input"]["input_id"], "unit_000001");
        assert_eq!(output.front(), Some(0.25));
        for expected in ["sent","tool","toolConsumed","consumed","spoken","sent"] {
            let update = messages.recv().await.unwrap();
            assert_eq!(update["kind"], expected);
            if expected == "spoken" { assert_eq!(update["text"], "公开"); }
        }
        send(&mut server, json!({"type":"session.closed","reason":"timeout"})).await.unwrap();
    };
    timeout(Duration::from_secs(7), async {
        let (result, _) = tokio::join!(session, peer);
        assert!(result.unwrap_err().contains("时长上限"));
    }).await.unwrap();
}
