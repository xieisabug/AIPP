use super::TemplateCache;

#[test]
fn test_template_cache_rechecks_each_preview_after_an_upgrade() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let cache = TemplateCache { files_hash: "new".into(), deps_hash: "deps".into() };
    std::fs::write(first.path().join(".aipp-template-hash"), "new").unwrap();
    assert!(cache.matches_copy(first.path(), "new"));
    assert!(!cache.matches_copy(second.path(), "new"));
    std::fs::write(second.path().join(".aipp-template-hash"), "old").unwrap();
    assert!(!cache.matches_copy(second.path(), "new"));
    assert!(!cache.matches_copy(first.path(), "next"));
}

#[test]
fn test_template_cache_requires_a_completed_install() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let cache = TemplateCache { files_hash: "files".into(), deps_hash: "deps".into() };
    std::fs::create_dir(dir.join("node_modules")).unwrap();
    assert!(!cache.dependencies_ready(dir, "deps"));
    std::fs::write(dir.join("node_modules/.aipp-ready"), b"").unwrap();
    assert!(cache.dependencies_ready(dir, "deps"));
    assert!(!cache.dependencies_ready(dir, "next"));
}
