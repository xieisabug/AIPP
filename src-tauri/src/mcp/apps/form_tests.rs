use super::*;
use serde_json::{json, Value};

fn app(endpoint: Value, fields: Value) -> AppDefinition {
    serde_json::from_value(json!({"id":"sample","name":"Example","version":"1","publisher":"Test",
        "category":"","description":"","platforms":["windows"],"form":{"version":2,"endpoint":endpoint},
        "connection":{"transport":"http","auth":"fields","url":"https://example.org/mcp"},"fields":fields}))
    .unwrap()
}
fn address(kind: &str) -> AppDefinition {
    app(
        json!({"kind":kind,"field":"base","suffix":"/api/v1/mcp"}),
        json!([{"key":"base","label":"地址","kind":"url","required":true}]),
    )
}

#[test]
fn test_endpoint_base_and_full_are_distinct_and_reject_unsafe_input() {
    let bind = |kind: &str, input: &str| {
        let mut a = address(kind);
        a.bind_instance(&HashMap::from([("base".into(), input.into())]))?;
        Ok::<_, String>(a.connection.url)
    };
    for input in ["https://team.example.org/proxy/", "https://team.example.org/proxy/api/v1/mcp"] {
        assert_eq!(bind("base", input).unwrap(), "https://team.example.org/proxy/api/v1/mcp");
    }
    assert!(bind("full", "https://team.example.org/").is_err());
    for input in [
        "http://team.example.org",
        "https://user@team.example.org",
        "https://team.example.org?key=1",
        "https://team.example.org/#x",
        "https://team.example.org/%20",
        "https://127.0.0.1",
        "https://team.local",
        "https://foo.invalid",
    ] {
        assert!(bind("base", input).is_err(), "{input}");
    }
}

#[test]
fn test_template_and_region_are_bounded() {
    let mut a = app(
        json!({"kind":"template","field":"team","template":"https://{value}.example.org/mcp"}),
        json!([{"kind":"text","key":"team","label":"租户","required":true}]),
    );
    for t in ["evil.org", "abc/key", "a@b", "..", "a?b"] {
        assert!(a.bind_instance(&HashMap::from([("team".into(), t.into())])).is_err());
    }
    a.bind_instance(&HashMap::from([("team".into(), "my-team".into())])).unwrap();
    assert_eq!(a.connection.url, "https://my-team.example.org/mcp");
    let mut a = app(
        json!({"kind":"region","field":"site","choices":{"us":"https://us.example.org"}}),
        json!([{"kind":"select","key":"site","label":"区域","required":true,"default":"us","options":[{"label":"US","value":"us"}]}]),
    );
    a.bind_instance(&HashMap::new()).unwrap();
    assert_eq!(a.connection.url, "https://us.example.org/");
    assert!(a.bind_instance(&HashMap::from([("site".into(), "uk".into())])).is_err());
}

#[test]
fn test_condition_prunes_hidden_secrets_and_validates_rules() {
    let mut a = app(
        json!({"kind":"fixed"}),
        json!([
            {"kind":"boolean","key":"on","label":"启用"},
            {"key":"key","kind":"password","secret":true,"required":true,"label":"Key","query_param":"key","visible_when":{"field":"on","equals":"true"}},
            {"key":"limit","kind":"number","label":"限制","default":"2","header":"X-Limit"},
            {"key":"tags","kind":"multiselect","label":"标签","options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]}
        ]),
    );
    a.form.as_mut().unwrap().rules =
        serde_json::from_value(json!({"limit":{"min":1,"max":3},"key":{"pattern":"[a-z]+","min_length":3}}))
            .unwrap();
    let mut values = HashMap::from([("key".into(), "abc".into()), ("tags".into(), "a,b".into())]);
    let (config, b) = a.configuration(&values).unwrap();
    assert_eq!(b.headers["x-limit"], "2");
    assert!(b.query.is_empty() && !config.contains_key("key"));
    values.insert("on".into(), "true".into());
    let (config, b) = a.configuration(&values).unwrap();
    assert_eq!(b.query["key"], "abc");
    assert!(!config.contains_key("key"));
    for (k, v) in [("limit", "4"), ("key", "aa"), ("key", "123"), ("tags", "a,a"), ("tags", "c")] {
        let mut invalid = values.clone();
        invalid.insert(k.into(), v.into());
        assert!(a.configuration(&invalid).is_err());
    }
}

#[test]
fn test_confirmation_pins_method_and_schema_without_using_request_as_recipe() {
    let mut a = app(json!({"kind":"fixed"}), json!([]));
    a.form=Some(serde_json::from_value(json!({"version":2,"endpoint":{"kind":"fixed"},"method":"key","label":"Key",
        "alternatives":[{"method":"login","label":"登录","connection":{"transport":"http","auth":"oauth","url":"https://login.example.org/mcp"},"fields":[]}]})).unwrap());
    let mut req: super::super::ConnectRequest =
        serde_json::from_value(json!({"app_id":"sample","request_id":"abc","label":"Sample","method":"login",
        "expected":{"version":a.version,"connection":a.connection,"fields":a.fields,"form":a.form},
        "http_destination":"https://other.example.org/mcp"}))
        .unwrap();
    assert!(confirm(&mut a.clone(), &req).is_err());
    req.http_destination = Some("https://login.example.org/mcp".into());
    confirm(&mut a, &req).unwrap();
    assert_eq!(a.connection.auth, "oauth");
    assert!(confirm(&mut a, &req).is_err());
    a.form.as_mut().unwrap().version = 3;
    assert!(catalog::validate_app(&a).is_err());
}

#[test]
fn test_helper_contract_when_provided() {
    let Ok(path) = std::env::var("AIPP_MCP_FIXTURE") else { return };
    let data: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(!data.is_empty());
    for raw in data {
        let a: AppDefinition = serde_json::from_value(raw.clone()).unwrap();
        catalog::validate_app(&a).unwrap_or_else(|e| panic!("{}: {e}", a.id));
    }
}

#[test]
fn test_local_scope_and_secret_environment_are_distinct_from_argv() {
    let mut a = app(
        json!({"kind":"fixed"}),
        json!([
            {"key":"password","kind":"password","secret":true,"required":true,"label":"Key"},
            {"key":"project","kind":"text","required":true,"label":"项目"}
        ]),
    );
    a.version = "1.0.0".into();
    a.connection.url = "https://registry.npmjs.org/@scope/package".into();
    a.connection.transport = "local_mcp".into();
    a.connection.auth = "none".into();
    a.connection.local_mcp=Some(serde_json::from_value(json!({"package":"@scope/package","version":"1.0.0",
        "targets":["windows-x86_64"],"node_min":"18.17.0","integrity":"sha512-bBCX6nuEd1u4X3aLqKMTWOplaC4wUJg0ZreaT9f9Yv4Amnlgu1zw/ssHLY+AIfCW9Ll4AoStDbHzOXv1dBrYjw=="})).unwrap());
    a.form.as_mut().unwrap().rules =
        serde_json::from_value(json!({"password":{"env":"MCP_TOKEN"},"project":{"argument":"project"}})).unwrap();
    let (mut config, secrets) = a
        .configuration(&HashMap::from([("password".into(), "example".into()), ("project".into(), "a b".into())]))
        .unwrap();
    assert!(!config.contains_key("password"));
    config.extend(secrets.headers);
    let mut cmd = tokio::process::Command::new("node");
    a.form.as_ref().unwrap().apply_local(&mut cmd, &config);
    assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), vec![std::ffi::OsStr::new("--project=a b")]);
    assert_eq!(cmd.as_std().get_envs().next().unwrap().0, "MCP_TOKEN");
    for invalid in [json!({"env":"NODE_OPTIONS"}), json!({"argument":"key"})] {
        a.form.as_mut().unwrap().rules.insert("password".into(), serde_json::from_value(invalid).unwrap());
        assert!(catalog::validate_app(&a).is_err());
    }
}

#[test]
fn test_legacy_snapshot_stays_pinned_until_explicit_update() {
    use super::super::{definition, init, ConnectRequest};
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE mcp_server(id INTEGER PRIMARY KEY);INSERT INTO mcp_server VALUES(42)")
        .unwrap();
    init(&conn).unwrap();
    let latest = address("base");
    let mut original = latest.clone();
    original.form = None;
    original.connection.url = "https://team.example.org/api/v1/mcp".into();
    original.fields[0].kind = "ragflow_url".into();
    conn.execute(
        "INSERT INTO app_connection(server_id,request_id,app_id,definition,label,config,status)
        VALUES(42,'original','sample',?1,'label','{}','available')",
        [serde_json::to_string(&original).unwrap()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO app_directory_detail VALUES('sample',?1,'1','tag',0)",
        [serde_json::to_string(&latest).unwrap()],
    )
    .unwrap();
    let mut req:ConnectRequest=serde_json::from_value(json!({"app_id":"sample","server_id":42,"label":"Sample",
        "request_id":"abc","expected":{"version":latest.version,"connection":latest.connection,"fields":latest.fields,"form":latest.form},
        "http_destination":original.connection.url,"values":{"base":"https://team.example.org"}})).unwrap();
    let saved = definition(&conn, &req).unwrap();
    assert!(saved.form.is_none());
    assert_eq!(saved.connection.url, original.connection.url);
    req.update_http_definition = true;
    let mut upgraded = definition(&conn, &req).unwrap();
    confirm(&mut upgraded, &req).unwrap();
    assert_eq!(upgraded.connection.url, original.connection.url);
    req.update_http_definition = false;
    assert!(definition(&conn, &req).unwrap().form.is_none());
}
