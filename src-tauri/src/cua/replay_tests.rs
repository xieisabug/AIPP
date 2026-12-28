#[test]
fn test_cua_context_not_built_without_an_enabled_session() {
    save(Version::default(), "typed", || panic!("unexpected content collection"));
    assert!(!active(Version::default()));
}

#[test]
fn test_cua_context_prunes_only_owned_records_by_age_and_budget() {
    let root = tempfile::tempdir().unwrap();
    let keep = root.path().join("other.cua");
    fs::write(&keep, b"unrelated").unwrap();
    let mut archive = Archive::open(root.path().to_owned());
    for n in 0..3 {
        let path = root.path().join(format!("trace-test.{n}.cua"));
        fs::write(&path, b"fixture").unwrap();
        let time = if n == 0 { SystemTime::UNIX_EPOCH } else { SystemTime::now() };
        let size = if n == 2 { LIMIT } else { 7 };
        archive.files.push_back((time, path, size));
        archive.bytes += size;
        if n == 0 {
            archive.prune();
            assert_eq!(archive.bytes, 0);
        }
    }
    archive.prune();
    assert_eq!(archive.files.len(), 1);
    assert!(root.path().join("trace-test.2.cua").exists());
    assert!(keep.exists());
}

#[test]
#[ignore = "requires the Windows account, DPAPI and PowerShell"]
fn test_cua_context_can_read_complete_task_after_end() {
    use genai::chat::{ChatMessage, ContentPart, MessageContent};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("cua-context");
    let mut archive = Archive::open(dir.clone());
    let mut request = messages(&[
        ChatMessage::user("previous question"),
        ChatMessage::assistant("previous answer"),
        ChatMessage::user(MessageContent::from_parts(vec![
            ContentPart::from_text("actual goal and controls"),
            ContentPart::from_binary_base64("image/jpeg", "YWJj", None),
        ])),
    ]);
    request["system"] = json!("fixture system prompt");
    let events = [
        ("transcription", json!({"text":"打开设置"})),
        ("route", json!({"mode":"operate"})),
        ("vision_request", request),
        ("vision_response", json!({"text":"click 100 200"})),
        ("action_result", json!({"result":{"Err":"目标不在共享范围内"}})),
        ("end", json!({})),
    ];
    for (i, (stage, data)) in events.into_iter().enumerate() {
        let record = Record {
            version: Version { session_id: 5, scope_epoch: 2, turn_rev: 3 },
            stage,
            data,
            time: chrono::Utc::now(),
        };
        archive.write(i as u64 + 1, record).unwrap();
    }
    drop(archive);
    for file in fs::read_dir(&dir).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture system prompt"));
    }
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scripts/cua-context.ps1");
    let read = |args: &[&str]| {
        let output = std::process::Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .arg("-Root")
            .arg(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|s| {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| panic!("invalid record: {s}"))
            })
            .collect::<Vec<_>>()
    };
    let rows = read(&[]);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0]["data"]["text"], "打开设置");
    assert_eq!(rows[2]["data"]["system"], "fixture system prompt");
    assert_eq!(rows[2]["data"]["messages"][2]["parts"][0]["text"], "actual goal and controls");
    assert_eq!(rows[2]["data"]["messages"][2]["parts"][1]["media"], 0);
    assert!(!rows[2].to_string().contains("YWJj"));
    assert_eq!(rows[4]["data"]["result"]["Err"], "目标不在共享范围内");
    assert_eq!(rows[5]["stage"], "end");
    let export = root.path().join("review");
    let media = read(&["-Sequence", "3", "-ExportMedia", export.to_str().unwrap()]);
    assert_eq!(fs::read(media[0]["data"]["media"][0].as_str().unwrap()).unwrap(), b"abc");
}
