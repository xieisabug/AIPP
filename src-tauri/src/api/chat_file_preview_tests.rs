use super::*;
use std::io::Write;

#[test]
fn test_linked_table_requires_range_and_detects_changes() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"abc,def\r\n").unwrap();
    let handle = File::open(file.path()).unwrap();
    let meta = handle.metadata().unwrap();
    let entry = Arc::new(OpenFile {
        owner: "chat_ui".into(),
        file: Mutex::new(handle),
        size: meta.len(),
        modified: meta.modified().ok(),
        mime: "text/csv".into(),
        table: true,
    });
    let fetch = |range: Option<&str>| {
        let mut request = Request::builder().header(header::ORIGIN, "http://tauri.localhost");
        if let Some(value) = range {
            request = request.header(header::RANGE, value);
        }
        serve_file(Some(entry.clone()), request.body(vec![]).unwrap())
    };
    let partial = fetch(Some("bytes=4-6"));
    assert_eq!(partial.status(), 206);
    assert_eq!(partial.body(), b"def");
    assert_eq!(partial.headers()[header::CONTENT_RANGE], "bytes 4-6/9");
    assert_eq!(partial.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "http://tauri.localhost");
    assert_eq!(fetch(None).status(), 400);
    assert_eq!(fetch(Some("bytes=10-20")).status(), 416);
    file.write_all(b"new").unwrap();
    assert_eq!(fetch(Some("bytes=0-2")).status(), 409);
    assert_eq!(serve_file(None, Request::new(vec![])).status(), 404);
}

#[test]
fn test_inspect_path_status_distinguishes_file_directory_and_missing() {
    let dir = tempfile::tempdir().unwrap();
    let dotted_dir = dir.path().join("release.v1.2");
    std::fs::create_dir(&dotted_dir).unwrap();
    let file_path = dir.path().join("report.md");
    std::fs::write(&file_path, "# ok").unwrap();
    let missing_path = dir.path().join("does-not-exist.md");

    assert_eq!(inspect_path_status(dir.path()), "directory");
    assert_eq!(inspect_path_status(&dotted_dir), "directory");
    assert_eq!(inspect_path_status(&file_path), "file");
    assert_eq!(inspect_path_status(&missing_path), "missing");
}

#[test]
fn test_expand_tilde_chat_path_expands_home_prefix() {
    if let Some(home) = dirs::home_dir() {
        assert_eq!(expand_tilde_chat_path("~"), home);
        assert_eq!(expand_tilde_chat_path("~/docs/report.md"), home.join("docs/report.md"));
        assert_eq!(expand_tilde_chat_path("~\\docs\\report.md"), home.join("docs\\report.md"));
    }
    assert_eq!(
        expand_tilde_chat_path("~other/report.md"),
        std::path::PathBuf::from("~other/report.md")
    );
    assert_eq!(expand_tilde_chat_path("src/main.rs"), std::path::PathBuf::from("src/main.rs"));
}

#[test]
fn test_inspect_paths_with_workspace_handles_relative_dedup_invalid_and_limit() {
    let workspace = tempfile::tempdir().unwrap();
    let nested_dir = workspace.path().join("docs");
    std::fs::create_dir(&nested_dir).unwrap();
    let nested_file = nested_dir.join("spec.md");
    std::fs::write(&nested_file, "# spec").unwrap();
    let abs_file = workspace.path().join("abs.txt");
    std::fs::write(&abs_file, "ok").unwrap();

    let mut resolve_calls = 0usize;
    let abs_str = abs_file.to_string_lossy().into_owned();
    let results = inspect_paths_with_workspace(
        vec![
            abs_str.clone(),
            abs_str.clone(), // duplicate
            "docs/spec.md".into(),
            "docs".into(),
            "docs/missing.md".into(),
            "".into(),
            "   ".into(),
            "bad\0path".into(),
        ],
        || {
            resolve_calls += 1;
            Some(workspace.path().to_path_buf())
        },
    );

    // Workspace directory lookup is cached once per batch even with multiple relative paths
    assert_eq!(resolve_calls, 1);
    assert_eq!(results.get(&abs_str).map(String::as_str), Some("file"));
    assert_eq!(results.get("docs/spec.md").map(String::as_str), Some("file"));
    assert_eq!(results.get("docs").map(String::as_str), Some("directory"));
    assert_eq!(results.get("docs/missing.md").map(String::as_str), Some("missing"));
    assert_eq!(results.get("").map(String::as_str), Some("missing"));
    assert_eq!(results.get("   ").map(String::as_str), Some("missing"));
    assert_eq!(results.get("bad\0path").map(String::as_str), Some("missing"));

    // Without workspace directory, relative paths safely report missing
    let no_ws = inspect_paths_with_workspace(vec!["docs/spec.md".into(), abs_str.clone()], || None);
    assert_eq!(no_ws.get("docs/spec.md").map(String::as_str), Some("missing"));
    assert_eq!(no_ws.get(&abs_str).map(String::as_str), Some("file"));

    // Batch size is capped at MAX_INSPECT_CHAT_PATHS unique entries
    let many: Vec<String> = (0..(MAX_INSPECT_CHAT_PATHS + 10))
        .map(|i| workspace.path().join(format!("missing_{i}.md")).to_string_lossy().into_owned())
        .collect();
    let capped = inspect_paths_with_workspace(many, || None);
    assert_eq!(capped.len(), MAX_INSPECT_CHAT_PATHS);
}
