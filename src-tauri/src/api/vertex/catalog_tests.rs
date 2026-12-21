use super::*;
use serde_json::json;

#[tokio::test]
async fn test_vertex_helper_catalog_rejects_invalid_responses_and_reads_modalities() {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let path = "/api/models/vertex";
    let request = || http.get(format!("{}{path}", mockito::server_url()));
    let model = |code: &str| json!({
        "code":code, "name":"Test", "vision_support":true, "audio_support":false, "video_support":true
    });
    let body = |models: serde_json::Value| json!({
        "schema_version": 1, "provider": "vertex", "permission_checked": false, "models": models
    }).to_string();
    for invalid in ["<html></html>".to_string(), body(json!([model("unknown-test")])),
        body(json!([model("gemini-../bad")])), body(json!([]))] {
        let response = mockito::mock("GET", path).with_body(invalid).create();
        assert!(download(request()).await.is_err());
        response.assert();
    }
    let failure = mockito::mock("GET", path).with_status(503).create();
    assert!(download(request()).await.err().unwrap().contains("503"));
    drop(failure);
    let mut legacy = model("gemini-4-hydrogen");
    legacy["express"] = json!(false);
    let catalog = body(json!([model("gemini-test"), legacy]));
    let success = mockito::mock("GET", path).with_body(catalog).create();
    let models = download(request()).await.unwrap();
    success.assert();
    assert_eq!(models[0].code, "gemini-test");
    assert!(models[0].vision_support && !models[0].audio_support && models[0].video_support);
    assert_eq!(models[1].code, "gemini-4-hydrogen");
}
