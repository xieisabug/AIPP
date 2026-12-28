use super::*;

#[test]
fn test_app_skills_select_all_declared_packages_and_only_their_mapped_directories() {
    let catalog: Vec<OfficialSkill> = serde_json::from_value(serde_json::json!([
        {"id":"other","name":"other"},
        {"id":"guide","name":"guide","dirs":[{"from":"a","to":"a"}]},
        {"id":"tools","name":"tools","dirs":[{"from":"b","to":"b"},{"from":"c","to":"c"}]}
    ])).unwrap();
    let selected = packages(&["guide".into(), "tools".into(), "guide".into()], &catalog).unwrap();
    let targets: Vec<_> = selected.iter().flat_map(|s| s.dirs.iter().map(|d| d.to.as_str())).collect();
    assert_eq!(targets, ["a", "b", "c"]);
    assert!(packages(&["missing".into()], &catalog).unwrap_err().contains("missing"));
    assert!(packages(&["other".into()], &catalog).unwrap_err().contains("安装目录无效"));
}
