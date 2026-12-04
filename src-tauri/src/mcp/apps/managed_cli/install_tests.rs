use super::*;
use std::io::Write;

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn archive(bytes: &[u8]) -> Archive {
    Archive {
        binary: Some("sample.exe".into()),
        skills: Some("release/skills".into()),
        sha256: hash(bytes),
        url: "https://example.org/sample.zip".into(),
    }
}

#[test]
fn existing_account_can_select_a_new_toolset_without_replacing_the_installed_recipe() {
    let dir = tempfile::tempdir().unwrap();
    let installed: Manifest = serde_json::from_value(serde_json::json!({
        "executable":"sample", "version":"1.0.0", "platforms":{}, "environment_prefix":"TEST_",
        "private_dirs":[], "identity":{"argv":["whoami"],"ids":["/id"],"labels":[]},
        "login":{"begin":["login"],"complete":["check"]}, "probe_tool":"recent_videos",
        "tools":[{"name":"recent_videos","description":"Account","argv":["video","list"]}]
    })).unwrap();
    let mut current = installed.clone();
    current.tools = serde_json::from_value(serde_json::json!([{"name":"cli_help","description":"查看说明",
        "argv":["--help"],"output":"text"}])).unwrap();
    current.probe_tool = Some("cli_help".into());
    assert!(super::super::save_toolset(dir.path(), &installed, &installed).unwrap().is_none());
    let digest = super::super::save_toolset(dir.path(), &installed, &current).unwrap().unwrap();
    let mut active = installed.clone();
    super::super::load_toolset(dir.path(), &digest, &mut active).unwrap();
    assert_eq!(active.tools.len(), 1);
    assert_eq!(active.tools[0].name, "cli_help");
    assert_eq!(active.probe_tool.as_deref(), Some("cli_help"));
    assert!(matches!(active.tools[0].output, Some(super::super::manifest::ToolOutput::Text)));
    fs::write(dir.path().join(format!("tools-{digest}.json")), b"[]").unwrap();
    assert!(super::super::load_toolset(dir.path(), &digest, &mut active).is_err());
    assert_eq!(installed.probe_tool.as_deref(), Some("recent_videos"));
}

#[tokio::test]
#[ignore = "requires both pinned CLI binaries and the helper manifests"]
async fn help_tools_return_the_complete_native_stdout() {
    let manifests = PathBuf::from(std::env::var_os("AIPP_CLI_REVIEW_MANIFESTS").unwrap());
    for (id, binary_var) in [("feishu-cli", "AIPP_TEST_LARK_BIN"), ("douyin-cli", "AIPP_TEST_DOUYIN_BIN")] {
        let recipe: Manifest = serde_json::from_slice(&fs::read(manifests.join(format!("{id}.json"))).unwrap()).unwrap();
        recipe.validate().unwrap();
        let installation = super::super::Installation {
            app_id: id.into(), recipe, program: std::env::var_os(binary_var).unwrap().into(), reuse: false,
        };
        let dir = tempfile::tempdir().unwrap();
        let help = installation.recipe.tools.iter().find(|tool| tool.name == "cli_help").unwrap();
        let argv = help.arguments(&serde_json::Map::new()).unwrap();
        assert_eq!(argv, ["--help"]);
        let expected = installation.command(dir.path(), &["--help".into()]).unwrap().output().await.unwrap();
        assert!(expected.status.success() && expected.stdout.contains(&b'\n'));
        let actual = installation.run_tool(dir.path(), help, &argv).await.unwrap();
        assert_eq!(actual.as_bytes(), expected.stdout);
    }
}

#[test]
fn declared_parameters_stay_single_flag_values_and_match_the_discovery_schema() {
    let tool: super::super::manifest::Tool = serde_json::from_value(serde_json::json!({
        "name":"search_videos","description":"search","argv":["search","video","--count","5"],
        "parameters":{"keyword":{"flag":"--keyword","description":"关键词"}}
    })).unwrap();
    let args = |value| serde_json::from_value(value).unwrap();
    assert_eq!(tool.input_schema()["required"], serde_json::json!(["keyword"]));
    assert_eq!(tool.arguments(&args(serde_json::json!({"keyword":"--debug 户外 徒步"}))).unwrap(),
        ["search","video","--count","5","--keyword=--debug 户外 徒步"]);
    for invalid in [serde_json::json!({}), serde_json::json!({"keyword":3}),
        serde_json::json!({"keyword":"x","count":100}), serde_json::json!({"keyword":"a\nb"})] {
        assert!(tool.arguments(&args(invalid)).is_err());
    }
    let text: super::super::manifest::Tool = serde_json::from_value(serde_json::json!({
        "name":"read_video_text","description":"text","argv":["video","text"],
        "parameters":{"video_id":{"flag":"--video-id","description":"作品 ID","digits_only":true}}
    })).unwrap();
    assert!(text.arguments(&args(serde_json::json!({"video_id":"1e12"}))).is_err());
    assert_eq!(text.arguments(&args(serde_json::json!({"video_id":"7512345678901234567"}))).unwrap()[2],
        "--video-id=7512345678901234567");
}

#[test]
fn local_mode_filters_execution_and_replaces_the_account_probe() {
    let mut recipe: Manifest = serde_json::from_value(serde_json::json!({
        "executable":"sample", "version":"1.0.0", "platforms":{}, "environment_prefix":"TEST_",
        "private_dirs":[], "identity":{"argv":["whoami"],"ids":["/id"],"labels":[]},
        "login":{"begin":["login"],"complete":["check"]}, "probe_tool":"private_calendar",
        "tools":[{"name":"private_calendar","description":"Account","argv":["calendar"]},
                 {"name":"guides","description":"Local","argv":["skills","list"],"local":true}]
    })).unwrap();
    super::super::select_local_tools(&mut recipe).unwrap();
    assert_eq!(recipe.probe_tool.as_deref(), Some("guides"));
    assert_eq!(recipe.tools.len(), 1);
    assert_eq!(recipe.tools[0].name, "guides");
    recipe.tools[0].local = false;
    assert!(super::super::select_local_tools(&mut recipe).is_err());
}

#[test]
fn installed_skills_use_the_catalog_name_and_keep_their_identifiers() {
    let temp = tempfile::tempdir().unwrap();
    let db_dir = temp.path().join("db");
    fs::create_dir(&db_dir).unwrap();
    let db = rusqlite::Connection::open(db_dir.join("mcp.db")).unwrap();
    db.execute_batch("CREATE TABLE app_directory_detail(payload TEXT)").unwrap();
    for (exe, app_name) in [("lark-cli.exe", "飞书"), ("douyin-open-cli.exe", "抖音")] {
        let app = serde_json::json!({"name":app_name, "connection":{
            "transport":"managed_cli", "managed_cli":{"executable":exe}
        }});
        db.execute("INSERT INTO app_directory_detail VALUES(?1)", [app.to_string()]).unwrap();
        let package = temp.path().join("managed-cli/packages").join(hash(exe.as_bytes()));
        let skill = package.join("skills/sample");
        fs::create_dir_all(&skill).unwrap();
        fs::write(package.join("version.json"), serde_json::to_vec(&(exe, "1.0.0")).unwrap()).unwrap();
        fs::write(skill.join("SKILL.md"), "---\nname: Sample\ndescription: Test skill\n---\nSample").unwrap();
    }
    let scanner = crate::skills::scanner::SkillScanner::new(temp.path().join("home"), temp.path().into());
    let skills = scanner.scan_all();
    for (id, group) in [("managed_cli_lark-cli.exe:sample", "插件 · 飞书"),
                        ("managed_cli_douyin-open-cli.exe:sample", "插件 · 抖音")] {
        assert_eq!(skills.iter().find(|s| s.identifier == id).unwrap().source_display_name, group);
        assert_eq!(scanner.get_skill(id).unwrap().source_display_name, group);
    }
}

#[test]
fn test_reuse_extracts_only_skills_and_dependencies_from_same_zip() {
    let bytes = zip(&[
        ("sample.exe", b"binary"),
        ("release/skills/sample/SKILL.md", b"skill"),
        ("release/skills/sample/references/info.md", b"reference"),
    ]);
    let temp = tempfile::tempdir().unwrap();
    unpack(&archive(&bytes), None, &bytes, temp.path(), &mut HashSet::new(), &mut 0).unwrap();
    assert!(!temp.path().join("bin").exists());
    assert_eq!(
        fs::read(temp.path().join("skills/sample/references/info.md")).unwrap(),
        b"reference"
    );
}

#[test]
fn test_package_rejects_invalid_digest_or_escaping_skill_before_activation() {
    let temp = tempfile::tempdir().unwrap();
    let bytes = zip(&[("release/skills/../../outside", b"unexpected")]);
    let mut spec = archive(&bytes);
    assert!(unpack(&spec, Some("sample.exe"), &bytes, temp.path(), &mut HashSet::new(), &mut 0)
        .is_err());
    spec.sha256 = "0".repeat(64);
    assert!(unpack(&spec, Some("sample.exe"), &bytes, temp.path(), &mut HashSet::new(), &mut 0)
        .unwrap_err()
        .contains("SHA-256"));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

// Release verification uses the reviewed helper catalog and archives supplied by the caller.
#[test]
#[ignore = "requires local copies of the two reviewed releases"]
fn test_reviewed_windows_packages_install_cli_and_discover_skills() {
    let assets = PathBuf::from(
        std::env::var_os("AIPP_CLI_REVIEW_ASSETS").expect("reviewed archive directory"),
    );
    let manifests = PathBuf::from(
        std::env::var_os("AIPP_CLI_REVIEW_MANIFESTS").expect("helper manifest directory"),
    );
    for (id, files) in
        [("feishu-cli", vec!["lark.zip", "skills.zip"]), ("douyin-cli", vec!["douyin.zip"])]
    {
        let def: Manifest =
            serde_json::from_slice(&fs::read(manifests.join(format!("{id}.json"))).unwrap())
                .unwrap();
        def.validate().unwrap();
        let target = &def.platforms["windows-x86_64"];
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("managed-cli/packages").join(hash(id.as_bytes()));
        fs::create_dir_all(&package).unwrap();
        let mut seen = HashSet::new();
        let mut size = 0;
        for (archive, file) in target.archives.iter().zip(files) {
            unpack(
                archive,
                Some(&def.executable),
                &fs::read(assets.join(file)).unwrap(),
                &package,
                &mut seen,
                &mut size,
            )
            .unwrap();
        }
        let program = package.join("bin").join(&def.executable);
        verify_binary(&program, "windows", "x86_64", &target.binary_sha256).unwrap();
        assert!(verify_binary(&program, "windows", "aarch64", &target.binary_sha256).is_err());
        assert!(def.for_target("linux", "x86_64").is_ok());
        assert!(def.for_target("linux", "x86").is_err());
        assert_ne!(
            def.for_target("windows", "aarch64").unwrap().binary_sha256,
            target.binary_sha256
        );
        assert!(seen.iter().any(|s| s.ends_with("/skill.md")));
        assert!(seen.iter().any(|s| s.contains("/references/")));
        fs::write(
            package.join("version.json"),
            serde_json::to_vec(&(&def.executable, &def.version)).unwrap(),
        )
        .unwrap();
        fs::write(
            package.join("runtime.json"),
            serde_json::to_vec(&(&program, &target.binary_sha256)).unwrap(),
        )
        .unwrap();
        let scanner = crate::skills::scanner::SkillScanner::new(
            temp.path().join("home"),
            temp.path().to_owned(),
        );
        let prefix = format!("managed_cli_{}:", def.executable);
        let skills: Vec<_> =
            scanner.scan_all().into_iter().filter(|s| s.identifier.starts_with(&prefix)).collect();
        assert!(!skills.is_empty());
        for skill in &skills {
            assert!(scanner.get_skill(&skill.identifier).is_some(), "{}", skill.identifier);
        }
        if std::env::consts::OS == "windows" && super::super::platform::host_arch() == Ok("x86_64")
        {
            assert_eq!(
                super::super::skill_program(temp.path(), Path::new(&skills[0].file_path)),
                Some(program)
            );
        }
        println!("{id}: {} discoverable Skills", skills.len());
    }
}

#[test]
#[ignore = "requires local copies of the reviewed Unix releases"]
fn reviewed_unix_packages_match_target_and_install_layout() {
    let archives = PathBuf::from(std::env::var_os("AIPP_CLI_UNIX_ASSETS").unwrap());
    let manifests = PathBuf::from(std::env::var_os("AIPP_CLI_REVIEW_MANIFESTS").unwrap());
    let mut checked = 0;
    for app in ["feishu-cli", "douyin-cli"] {
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(manifests.join(format!("{app}.json"))).unwrap())
                .unwrap();
        manifest.validate().unwrap();
        for (target, platform) in &manifest.platforms {
            let (os, arch) = target.split_once('-').unwrap();
            if os == "windows" {
                continue;
            }
            let name = platform.executable.as_deref().unwrap();
            let archive = platform.archives.iter().find(|a| a.binary.is_some()).unwrap();
            let archive_name = archive.url.rsplit('/').next().unwrap();
            let dest = tempfile::tempdir().unwrap();
            let bytes = fs::read(archives.join(archive_name)).unwrap();
            unpack(archive, Some(name), &bytes, dest.path(), &mut HashSet::new(), &mut 0).unwrap();
            let binary = dest.path().join("bin").join(name);
            verify_binary(&binary, os, arch, &platform.binary_sha256).unwrap();
            let wrong = if arch == "x86_64" { "aarch64" } else { "x86_64" };
            assert!(verify_binary(&binary, os, wrong, &platform.binary_sha256).is_err());
            if archive.skills.is_some() {
                assert!(dest.path().join("skills/douyin-open-cli/SKILL.md").is_file());
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 9);
}

#[test]
fn test_architecture_check_rejects_wrong_pe_even_with_matching_digest() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture.exe");
    let mut bytes = vec![0; 70];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    for (machine, target, wrong) in
        [(0x8664u16, "x86_64", "aarch64"), (0xaa64, "aarch64", "x86_64")]
    {
        bytes[68..70].copy_from_slice(&machine.to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        verify_binary(&path, "windows", target, &hash(&bytes)).unwrap();
        assert!(verify_binary(&path, "windows", wrong, &hash(&bytes)).is_err());
        assert!(verify_binary(&path, "linux", target, &hash(&bytes)).is_err());
        assert!(verify_binary(&path, "windows", target, &"0".repeat(64)).is_err());
    }
}

#[test]
fn identity_requires_all_declared_conditions_and_a_stable_account_id() {
    use serde_json::json;
    let schema = serde_json::from_value(json!({
        "argv": ["identity"], "ids": ["/account/id"], "labels": ["/account/name"],
        "required": {"/type": "user", "/verified": true}
    }))
    .unwrap();
    let mut response =
        json!({"type":"user","verified":true,"account":{"id":"sample","name":"个人账号"}});
    let account = super::super::identify(&schema, &response).unwrap();
    assert_eq!((account.id.as_str(), account.label.as_deref()), ("sample", Some("个人账号")));
    response["account"]["name"] = json!("sample");
    assert!(super::super::identify(&schema, &response).unwrap().label.is_none());
    response["type"] = json!("bot");
    assert!(super::super::identify(&schema, &response).is_err());
    response["type"] = json!("user");
    response["verified"] = json!(false);
    assert!(super::super::identify(&schema, &response).is_err());
    response["verified"] = json!(true);
    response["account"]["id"] = json!(null);
    assert!(super::super::identify(&schema, &response).is_err());
}
