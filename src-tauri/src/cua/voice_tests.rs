use super::*;

#[tokio::test]
async fn test_moss_transcription_uses_selected_account_and_wav_only_for_asr() {
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let id = db.add_llm_provider("MOSS", "moss", "", false, true).unwrap();
    let code = "moss-transcribe-diarize-pro";
    for model in [code, "kimi-k3", "moss-image-sft-1.0", "moss-tts-1.5-flash"] {
        db.add_llm_model(model, id, model, "", false, false, false).unwrap();
    }
    let models = available(&db).unwrap();
    assert_eq!(models.len(), 1);
    assert!(models[0].transcription);
    assert_eq!(models[0].code, code);
    assert_eq!(vision_models(&db).unwrap()[0].code, "kimi-k3");
    assert!(transcription_target(&db, &models[0]).is_err());
    db.update_llm_provider_config(id, "api_key", "test-key").unwrap();
    assert_eq!(transcription_target(&db, &models[0]).unwrap().0, "https://api.moss.cn/v1/audio/transcriptions");
    db.update_llm_provider_config(id, "endpoint", &format!("{}/moss/v1", mockito::server_url())).unwrap();
    let (url, _, api_type) = transcription_target(&db, &models[0]).unwrap();
    assert_eq!(api_type, "moss");
    let mock = mockito::mock("POST", "/moss/v1/audio/transcriptions")
        .match_header("authorization", "Bearer test-key")
        .match_body(mockito::Matcher::Regex(r#"(?is)name="model".*moss-transcribe-diarize-pro.*name="file".*RIFF.*WAVE"#.into()))
        .with_body(r#"{"text":"查看图片"}"#)
        .create();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let text = request_transcript(&client, &url, "test-key", code, wave(&[0; 640]), Default::default()).await.unwrap();
    assert_eq!(text, "查看图片");
    mock.assert();
}

#[test]
fn test_deepseek_asr_follows_official_account_without_a_chat_model() {
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    let id = db.add_llm_provider("个人", "deepseek", "", true, true).unwrap();
    let other = db.add_llm_provider("DeepSeek", "openai_api", "", false, true).unwrap();
    db.conn.execute("UPDATE llm_provider SET description=NULL WHERE id=?", [other]).unwrap();
    db.update_llm_provider_config(other, "api_key", "other-key").unwrap();
    db.add_llm_model("DeepseekASR", other, DEEPSEEK_ASR, "", false, true, false).unwrap();
    let set = |name, value| db.update_llm_provider_config(id, name, value).unwrap();
    assert!(available(&db).unwrap().is_empty());
    set("api_key", "  ");
    assert!(available(&db).unwrap().is_empty());
    set("api_key", "vault://00000000-0000-4000-8000-000000000001");
    let models = available(&db).unwrap();
    assert_eq!(models.len(), 1);
    let model = &models[0];
    assert_eq!(model.name, "个人 / DeepseekASR");
    assert_eq!(model.value(), format!("DeepseekASR%%{id}"));
    assert!(model.transcription);
    assert!(db.get_model_for_request(&id, DEEPSEEK_ASR).is_err());
    assert!(vision_models(&db).unwrap().is_empty());
    for endpoint in ["", "https://api.deepseek.com/", "https://api.deepseek.com/v1"] {
        set("endpoint", endpoint);
        assert_eq!(available(&db).unwrap(), models);
        assert_eq!(transcription_target(&db, model).unwrap().0, "https://api.deepseek.com/v1/tools/asr");
    }
    for endpoint in [
        "https://proxy.example/v1", "https://api.deepseek.com.example/v1",
        "http://api.deepseek.com", "https://api.deepseek.com:8443", "invalid",
    ] {
        set("endpoint", endpoint);
        assert!(available(&db).unwrap().is_empty());
        assert!(transcription_target(&db, model).is_err());
    }
    set("endpoint", "");
    let second = db.add_llm_provider("工作", "deepseek", "", false, true).unwrap();
    db.update_llm_provider_config(second, "api_key", "test-key").unwrap();
    assert_eq!(available(&db).unwrap().len(), 2);
    db.update_llm_provider(id, "个人", "deepseek", "", false).unwrap();
    assert!(transcription_target(&db, model).is_err());
    assert_eq!(available(&db).unwrap()[0].llm_provider_id, second);
    db.update_llm_provider_config(second, "api_key", "").unwrap();
    assert!(available(&db).unwrap().is_empty());
}

#[tokio::test]
async fn test_deepseek_asr_posts_only_the_wav_file() {
    let path = "/v1/tools/asr";
    let endpoint = format!("{}{path}", mockito::server_url());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mock = mockito::mock("POST", path)
        .match_header("authorization", "Bearer test-key")
        .match_body(mockito::Matcher::Regex(concat!(
            r#"(?is)^--[^\r\n]+\r\ncontent-disposition: form-data; name="file"; filename="speech.wav"\r\n"#,
            r"content-type: audio/wav\r\n\r\nRIFF.{4}WAVE.{32}\x00{640}\r\n--[^\r\n]+--\r\n$"
        ).into()))
        .with_body(r#"{"request_id":"demo","duration_ms":20,"text":"打开设置"}"#)
        .create();
    let text = request_transcript(
        &client, &endpoint, "test-key", DEEPSEEK_ASR, wave(&[0; 640]), Default::default(),
    ).await.unwrap();
    assert_eq!(text, "打开设置");
    mock.assert();
}

#[test]
fn test_cua_input_override_is_scoped_and_reversible() {
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn
        .execute(
            "INSERT INTO llm_provider (id,name,api_type,description,is_official,is_enabled)
        VALUES (1,'A','openai_api','',0,1),(2,'B','openai_api','',0,1),(3,'C','openai_api','',0,0),
        (4,'D','modelbest','',0,1)",
            [],
        )
        .unwrap();
    for provider in 1..=3 {
        db.add_llm_model("DS", provider, "deepseek", "", false, false, false).unwrap();
        db.add_llm_model("ASR", provider, "whisper-1", "", false, false, false).unwrap();
    }
    db.add_llm_model("旧双工", 4, "MiniCPM-o-5.5", "", true, true, true).unwrap();
    assert_eq!(available(&db).unwrap().len(), 2);
    assert!(super::super::vision::available(&db).unwrap().is_empty());
    let row = &inputs(&db).unwrap()[0];
    assert!(set_input(&db, row.id, 2, "deepseek", "vision", true).is_err());
    set_input(&db, row.id, 1, "deepseek", "vision", true).unwrap();
    assert_eq!(super::super::vision::available(&db).unwrap()[0].value(), "deepseek%%1");
    set_input(&db, row.id, 1, "deepseek", "audio", true).unwrap();
    assert_eq!(available(&db).unwrap().len(), 3);
    set_input(&db, row.id, 1, "deepseek", "vision", false).unwrap();
    assert!(super::super::vision::available(&db).unwrap().is_empty());
    assert_eq!(available(&db).unwrap().len(), 3);
}

#[test]
fn test_cua_transcription_wav_and_response_boundary() {
    let wav = wave(&[7, 0, 2, 0]);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[24..28], &16000u32.to_le_bytes());
    assert_eq!(&wav[44..], &[7, 0, 2, 0]);
    assert!(transcript("好的，我会点发送").is_err());
    assert!(transcript(r#"{"transcript":"删除","reply":"已完成"}"#).is_err());
    assert_eq!(transcript(r#"{"transcript":"不要点发送"}"#).unwrap(), "不要点发送");
}

#[tokio::test]
async fn test_cua_transcription_api_uses_multipart_and_returns_only_text() {
    let path = "/cua-fixture/v1/audio/transcriptions";
    let endpoint = format!("{}{path}", mockito::server_url());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let success = mockito::mock("POST", path)
        .match_header("authorization", "Bearer test-key")
        .match_body(mockito::Matcher::Regex(r#"name="model"\r\n\r\nwhisper-1\r\n"#.into()))
        .match_header(
            "content-type",
            mockito::Matcher::Regex("^multipart/form-data; boundary=".into()),
        )
        .with_body(r#"{"text":"往上翻两页","answer":"点发送"}"#)
        .create();
    let result =
        request_transcript(&client, &endpoint, "test-key", "whisper-1", wave(&[0; 640]), Default::default()).await;
    assert_eq!(result.unwrap(), "往上翻两页");
    success.assert();
    drop(success);
    let failure = mockito::mock("POST", path).with_status(429).with_body("private error").create();
    let reason =
        request_transcript(&client, &endpoint, "", "whisper-1", wave(&[0; 640]), Default::default()).await.unwrap_err();
    assert!(reason.contains("429") && !reason.contains("private error"));
    failure.assert();
}

#[test]
fn test_cua_model_inputs_catalog_and_overrides_survive_rediscovery() {
    let db = LLMDatabase { conn: rusqlite::Connection::open_in_memory().unwrap() };
    db.create_tables().unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO llm_provider (id,name,api_type,description,is_official,is_enabled)
        VALUES (1,'DS','deepseek','',1,1),(2,'DS','openai_api','',0,1);
        INSERT INTO llm_provider_config (llm_provider_id,name,value)
        VALUES (2,'endpoint','https://proxy.example.org/v1');",
        )
        .unwrap();
    let code = "deepseek-flash";
    for provider in 1..=2 {
        db.add_llm_model("Flash", provider, code, "", false, false, false).unwrap();
    }
    db.add_llm_model("Flash", 1, "deepseek-flash-other", "", false, false, false).unwrap();
    let vision = || super::super::vision::available(&db).unwrap();
    assert_eq!(vision().len(), 1);
    assert_eq!(vision()[0].value(), "deepseek-flash%%1");
    let detail = || db.get_model_for_request(&1, code).unwrap().model;
    assert!(detail().vision_support);
    let row = detail();
    set_input(&db, row.id, 1, code, "vision", false).unwrap();
    set_input(&db, row.id, 1, code, "audio", true).unwrap();
    db.conn.execute("DELETE FROM llm_model WHERE id=?", [row.id]).unwrap();
    db.add_llm_model("New Flash", 1, code, "", true, false, false).unwrap();
    assert!(vision().is_empty());
    assert!(!detail().vision_support);
    assert!(detail().audio_support);
    assert_eq!(available(&db).unwrap()[0].value(), "deepseek-flash%%1");
}
