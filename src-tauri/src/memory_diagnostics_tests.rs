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
    let mut cua = LogFiles::with_prefix(dir.to_owned(), "cua-");
    let entry = json!({"event":"cua","stage":"locate"});
    cua.write(&entry).unwrap();
    assert!(current.path().exists());
    let path = fs::read_dir(dir).unwrap().flatten()
        .find(|item| item.file_name().to_string_lossy().starts_with("cua-")).unwrap().path();
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(), entry);
}

#[test]
fn test_diagnostics_probe_and_throttled_schema() {
    let throttled = json!({"action":"skip_throttled","entries":4,"cacheChars":1024,"conversationId":9});
    assert!(serde_json::from_value::<SnapshotEvent>(throttled).is_ok());

    let mut probe = json!({
        "action": "probe",
        "entries": 6,
        "cacheChars": 11678828,
        "heapUsed": 94000000,
        "heapLimit": 4294705152u64,
        "probe": {
            "hidden": false,
            "focused": true,
            "domNodes": 1650,
            "svgNodes": 12,
            "canvases": 1,
            "iframes": 0,
            "activeAvatars": 2,
            "alertingAvatars": 1,
            "pendingApprovals": 1,
            "inFlightSnapshots": 0,
            "inFlightPrefetches": 0,
            "oversizedConversations": 2
        }
    });
    assert!(serde_json::from_value::<SnapshotEvent>(probe.clone()).is_ok());

    probe["probe"]["extra"] = json!("not allowed");
    assert!(serde_json::from_value::<SnapshotEvent>(probe).is_err());
}

#[test]
fn test_spike_detector_triggers_on_spike_and_watermark_with_cooldown() {
    let mut detector = SpikeDetector::default();
    let t0 = Instant::now();
    let base = 400 * 1024 * 1024;
    let sample = |pid, private| RendererSample {
        pid,
        private,
        working_set: private,
        peak_commit: private,
    };

    assert!(detector.observe(&[sample(100, base)], t0).is_none());
    // +160 MiB jump triggers spike immediately
    let alert = detector
        .observe(&[sample(100, base + 160 * 1024 * 1024)], t0 + Duration::from_secs(30))
        .expect("spike expected");
    assert_eq!(alert.reason, "spike");
    assert_eq!(alert.pid, 100);
    assert_eq!(alert.prev_private, Some(base));
    assert_eq!(alert.delta, (160 * 1024 * 1024) as i64);

    // Another spike within cooldown is suppressed
    assert!(detector
        .observe(&[sample(100, base + 330 * 1024 * 1024)], t0 + Duration::from_secs(35))
        .is_none());

    // Crossing high watermark triggers watermark alert
    let wm = HIGH_WATERMARK_BYTES + 10 * 1024 * 1024;
    let alert2 = detector
        .observe(&[sample(200, wm)], t0 + Duration::from_secs(60))
        .expect("watermark expected");
    assert_eq!(alert2.reason, "watermark");
    assert_eq!(alert2.pid, 200);
    // Pid 100 was pruned when absent from sample
    assert!(!detector.last_private.contains_key(&100));

    // Repeated watermark within 60s cooldown is suppressed, then fires after cooldown
    assert!(detector.observe(&[sample(200, wm + 1024)], t0 + Duration::from_secs(90)).is_none());
    let alert3 = detector
        .observe(&[sample(200, wm + 2048)], t0 + Duration::from_secs(121))
        .expect("watermark after cooldown");
    assert_eq!(alert3.reason, "watermark");
}
