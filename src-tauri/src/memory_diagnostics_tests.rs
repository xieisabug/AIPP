use super::*;

#[test]
fn test_diagnostics_memory_counters_on_windows() {
    let process = process_memory(std::process::id());
    for field in ["workingSet", "peakWorkingSet", "private", "peakCommit"] {
        assert!(process[field].as_u64().unwrap() > 0, "{field}");
    }
    let system = system_memory().unwrap();
    assert!(system["commitLimit"].as_u64().unwrap() >= system["commit"].as_u64().unwrap());
}

#[test]
fn test_diagnostics_rejects_unstructured_values() {
    let mut event = json!({"action":"skip_oversized","entries":2,"cacheChars":8,
        "conversationId":21,"heapUsed":1048576,"heapLimit":4294967296u64});
    let parsed: SnapshotEvent = serde_json::from_value(event.clone()).unwrap();
    assert_eq!(parsed.conversation_id, Some(21));
    event["content"] = json!("not allowed");
    assert!(serde_json::from_value::<SnapshotEvent>(event.clone()).is_err());
    event.as_object_mut().unwrap().remove("content");
    event["action"] = json!("arbitrary text");
    assert!(serde_json::from_value::<SnapshotEvent>(event).is_err());
    assert_eq!(window_kind("custom-window-123"), "other");
}

#[test]
fn test_diagnostics_retention_and_immediate_readback() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let expired = dir.join("memory-100-1.jsonl");
    File::create(&expired).unwrap().set_modified(SystemTime::now() - KEEP).unwrap();
    let unrelated = dir.join("memory-user-notes.jsonl");
    fs::write(&unrelated, b"leave alone").unwrap();
    for i in 0..26 {
        File::create(dir.join(format!("memory-200-{i}.jsonl"))).unwrap().set_len(SEGMENT).unwrap();
    }
    let mut sink = LogFiles::new(dir.to_owned());
    let fault = json!({"event":"process_failed","oom":true});
    sink.write(&fault).unwrap();
    assert!(!expired.exists());
    assert!(unrelated.exists());
    let files = fs::read_dir(dir).unwrap().map(|item| item.unwrap()).collect::<Vec<_>>();
    assert_eq!(files.len(), 26); // 24 full segments, current segment, unrelated file
    let current = files.iter().find(|file| file.metadata().unwrap().len() == sink.bytes).unwrap();
    let raw = fs::read_to_string(current.path()).unwrap();
    assert!(raw.ends_with('\n'));
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), fault);
}
