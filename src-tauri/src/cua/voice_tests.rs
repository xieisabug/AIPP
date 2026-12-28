use super::*;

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
