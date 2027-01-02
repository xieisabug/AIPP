use super::*;
#[test]
fn test_scheduled_operations_only_include_current_task_grants() {
    let db = ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let t = db.create_task(&task()).unwrap();
    let has = || grants::has_scheduled_operations(&db, &t).unwrap();
    assert!(!has());
    db.conn.execute(
        "INSERT INTO operation_command(assistant,task,scope,name,spec,proof,created)
         VALUES(?1,0,'assistant','chat','{}','{}',0), (?1,?2,?3,'task','{}','{}',0)",
        params![t.assistant_id, t.id, store::binding(&t)],
    ).unwrap();
    assert!(has());
    let mut changed = t.clone();
    changed.task_prompt.push('!');
    assert!(!grants::has_scheduled_operations(&db, &changed).unwrap());
    db.conn.execute("UPDATE operation_command SET expires=0 WHERE task<>0", []).unwrap();
    assert!(!has());
}

fn step(v: Value) -> Step {
    serde_json::from_value(v).unwrap()
}
fn task() -> ScheduledTask {
    service::build_task(
        &service::TaskInput {
            name: "测试".into(),
            schedule: "every 1h".into(),
            assistant_id: 1,
            prompt: "检查".into(),
            deliver_policy: Some("if_needed".into()),
            ..Default::default()
        },
        &service::TaskDefaults { deliver_to: "owner_chat".into(), ..Default::default() },
        Utc::now(),
    )
    .unwrap()
}

#[test]
fn tool_output_keeps_structured_data_and_rejects_wrong_types() {
    let out = runner::tool_output(r#"[{"type":"text","text":"{\"count\":0}"}]"#);
    assert_eq!(out["json"]["count"], 0);
    let mut step = step(
        json!({"id":"w","kind":"mcp","params":{"room":"ops"},"condition":{"pointer":"/json/count","equals":0}}),
    );
    assert!(runner::check(&step, &out).is_ok());
    assert!(runner::check(&step, &json!({"json":{"count":"0"}})).is_err());
    let schema = json!({"required":["room"],"properties":{"room":{"type":"string"}}});
    assert!(check_params(&step, &schema).is_ok());
    step.params = json!({"room":1});
    assert!(check_params(&step, &schema).is_err());
    step.params = json!({});
    assert!(check_params(&step, &schema).is_err());
}
#[test]
fn drafting_does_not_grant_authority() {
    let t = task();
    let plan = json!({"steps":[{"id":"a","kind":"command","command":{"program":"python","args":["<vault:key>"],"cwd":"."}}]});
    assert!(validate(&serde_json::from_value(plan.clone()).unwrap()).is_err());
    assert!(args_plan(&json!({"operations":{"steps":[],"approved":true}})).is_err());
    let input = service::TaskInput {
        name: "自动".into(),
        schedule: "every 1h".into(),
        assistant_id: t.assistant_id,
        operations: Some(serde_json::from_value(plan).unwrap()),
        ..Default::default()
    };
    let draft = service::build_task(
        &input,
        &service::TaskDefaults { deliver_to: "owner_chat".into(), ..Default::default() },
        Utc::now(),
    )
    .unwrap();
    assert_eq!(draft.missed_policy, "skip");
    assert_eq!(draft.deliver_policy, "if_needed");
    assert!(!draft.is_enabled);
}

#[test]
fn ordered_inputs_and_conditions() {
    let src = step(
        json!({"id":"a","kind":"command","command":{"program":"python","args":[],"cwd":"."},"contains":["OK","latest"]}),
    );
    let dest = step(
        json!({"id":"b","kind":"mcp","serverId":1,"tool":"send","params":{"room":"one"},"input":{"step":"a","pointer":"/json/count","field":"text"}}),
    );
    let mut plan = Plan { ai: false, steps: vec![src.clone(), dest.clone()] };
    assert!(validate(&plan).is_ok());
    assert!(runner::check(&src, &json!({"stdout":"OK"})).is_err());
    assert!(runner::check(&src, &json!({"stdout":"OK latest"})).is_ok());
    let mut values = std::collections::HashMap::new();
    assert!(runner::input(&dest, &values).is_err());
    values.insert("a".into(), json!({"json":{"count":0}}));
    assert_eq!(runner::input(&dest, &values).unwrap().unwrap(), "0");
    plan.steps.reverse();
    assert!(validate(&plan).is_err());
    plan.steps[0].input.as_mut().unwrap().field = "room".into();
    assert!(check_params(&plan.steps[0], &json!({})).is_err());
}
#[test]
fn notifications_do_not_mark_failure_successful() {
    let t = task();
    let failed = runner::finish(&t, 0, Some("失败".into()), false, false);
    assert_eq!(failed.status, "failed");
    assert!(failed.notify);
    assert!(!runner::finish(&t, 1, None, false, false).notify);
    assert_eq!(
        runner::finish(&t, 1, Some("失败".into()), false, false).end_reason,
        "automation_partial"
    );
    assert_eq!(runner::finish(&t, 0, None, false, true).status, "cancelled");
}
#[test]
fn protected_tasks_require_user_control_even_after_an_edit() {
    let db =
        ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let tools = rusqlite::Connection::open_in_memory().unwrap();
    tools.execute("CREATE TABLE tool_grant(task INTEGER)", []).unwrap();
    let check = |id, planned| store::check_model_control(&db, &tools, id, planned);
    assert!(check(1, false).is_ok());
    assert!(check(1, true).is_err());
    tools.execute("INSERT INTO tool_grant VALUES(1)", []).unwrap();
    assert!(check(1, false).is_err());
    db.conn
        .execute(
            "INSERT INTO operation_command(assistant, task, scope, name, spec, proof, created)
        VALUES(9,2,'previous','test','{}','{}',0)",
            [],
        )
        .unwrap();
    assert!(check(2, false).is_err());
    assert!(check(3, false).is_ok());
    for key in ["approved", "authorized", "skip_review", "steps"] {
        assert!(args_plan(&json!({(key):true})).is_err());
    }
    assert!(clean(&json!({"token":"fake"})).is_err());
}

#[test]
fn stale_manual_and_due_requests_do_not_launch_a_replacement() {
    use crate::db::scheduled_task_db::{ClaimResult, OccurrenceClaim};
    let mut db =
        ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let t = db.create_task(&task()).unwrap();
    let due = t.next_run_at.unwrap();
    db.conn.execute("INSERT INTO schedule_plan(task,stamp) VALUES(?,'current')", [t.id]).unwrap();
    let plan = state(&db, t.id).unwrap();
    assert!(check_version(plan.as_ref(), Some("current")).is_ok());
    assert!(check_version(plan.as_ref(), None).is_err());
    assert_eq!(db.claim_reviewed_run(&t, Some("old"), "manual", due).unwrap(), ClaimResult::Stale);
    let mut edited = t.clone();
    edited.task_prompt = "新指令".into();
    db.update_task(&edited).unwrap();
    let claim = OccurrenceClaim {
        run_id: "timer".into(),
        scheduled_for: due,
        next_run_at: None,
        missed: vec![],
        main_missed: false,
        skip_reason: None,
        now: due,
    };
    assert_eq!(db.claim_occurrence(&t, due, &claim).unwrap(), ClaimResult::Stale);
    assert_eq!(
        db.claim_reviewed_run(&t, Some("current"), "manual", due).unwrap(),
        ClaimResult::Stale
    );
    assert_eq!(db.read_task(t.id).unwrap().unwrap().run_count, 0);
}

#[test]
fn draft_cannot_execute_even_if_pause_label_changes() {
    let d = ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    d.create_tables().unwrap();
    let t = d.create_task(&task()).unwrap();
    let rev = Revision {
        task: t.clone(),
        plan: Plan { ai: false, steps: vec![] },
        proof: vec![],
        relative: None,
    };
    d.conn
        .execute(
            "INSERT INTO schedule_plan(task,draft,stamp) VALUES(?,?,'one')",
            params![t.id, json!(rev).to_string()],
        )
        .unwrap();
    assert!(active(&d, &t).is_err());
    d.conn.execute("UPDATE schedule_plan SET approved=draft,draft=NULL", []).unwrap();
    assert!(active(&d, &t).unwrap().is_some());
    let mut other = t.clone();
    other.schedule_expr = "every 1m".into();
    assert!(active(&d, &other).is_err());
    d.conn.execute("UPDATE schedule_plan SET expires=1", []).unwrap();
    assert!(active(&d, &t).is_err());
    d.delete_task(t.id).unwrap();
    assert!(state(&d, t.id).unwrap().is_none());
}

#[test]
fn only_the_latest_review_can_activate_and_change_the_task() {
    let db =
        ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let mut original = task();
    original.is_enabled = false;
    let t = db.create_task(&original).unwrap();
    let mut rev = Revision {
        task: t.clone(),
        plan: Plan { ai: true, steps: vec![] },
        proof: vec![],
        relative: None,
    };
    rev.task.name = "新方案".into();
    db.conn
        .execute(
            "INSERT INTO schedule_plan(task,original,draft,stamp) VALUES(?,1,?,'new')",
            params![t.id, json!(rev).to_string()],
        )
        .unwrap();
    let token = |stamp: &str| hash(&json!([stamp, rev, t.updated_time, t.run_count, t.is_enabled]));
    let commit = |stamp: &str, expires: Option<i64>| {
        store::commit_revision(&db, t.id, stamp, &token(stamp), rev.clone(), true, expires)
    };
    assert!(commit("old", None).is_err());
    assert!(commit("new", Some(Utc::now().timestamp() + 1)).is_err());
    let original = db.read_task(t.id).unwrap().unwrap();
    assert_eq!(original.name, t.name);
    assert!(!original.is_enabled);
    assert!(active(&db, &original).unwrap().is_none());
    commit("new", None).unwrap();
    assert!(commit("new", None).is_err());
    let current = db.read_task(t.id).unwrap().unwrap();
    assert!(current.is_enabled);
    assert_eq!(current.name, "新方案");
    assert!(current.next_run_at.is_some());
    assert!(active(&db, &current).unwrap().unwrap().plan.ai);
    assert!(state(&db, t.id).unwrap().unwrap().draft.is_none());
}

#[cfg(desktop)]
#[tokio::test]
async fn paused_ai_to_authorized_timer_runs_once_and_revocation_blocks_next_step() {
    use crate::db::scheduled_task_db::{ClaimResult, OccurrenceClaim};
    let mut db =
        ScheduledTaskDatabase::from_connection(rusqlite::Connection::open_in_memory().unwrap());
    db.create_tables().unwrap();
    let mut initial = task();
    initial.is_enabled = false;
    let original = db.create_task(&initial).unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("sync.py"), "print('OK latest 0')").unwrap();
    let program = if cfg!(windows) { "python" } else { "python3" };
    let args = json!({"operations":{"ai":false,"steps":[{
        "id":"sync","kind":"command","command":{"program":program,"args":["-I","sync.py"],"cwd":dir.path()},
        "contains":["OK","latest"],"continueOnError":true
    }]}});
    let plan = args_plan(&args).unwrap().unwrap();
    let patch = service::TaskPatch {
        prompt: Some(String::new()),
        operations: Some(plan.clone()),
        ..Default::default()
    };
    let proposed = service::apply_patch(original.clone(), &patch, Utc::now()).unwrap();
    let id = store::save_draft(&db, Some(&original), proposed, plan, None, Caller::Model).unwrap();
    assert_eq!(db.read_task(id).unwrap().unwrap(), original);
    assert!(db.list_due_tasks(Utc::now() + chrono::Duration::days(1)).unwrap().is_empty());
    let row = state(&db, id).unwrap().unwrap();
    let mut rev = row.draft.unwrap();
    validate(&rev.plan).unwrap();
    rev.proof =
        vec![command::fingerprint(rev.plan.steps[0].command.as_ref().unwrap(), false).unwrap()];
    let token = hash(&json!([row.stamp, rev, original.updated_time, original.run_count, false]));
    store::commit_revision(&db, id, &row.stamp, &token, rev, true, None).unwrap();
    let current = db.read_task(id).unwrap().unwrap();
    let due = current.next_run_at.unwrap();
    let claim = OccurrenceClaim {
        run_id: "sync".into(),
        scheduled_for: due,
        next_run_at: Some(due + chrono::Duration::hours(1)),
        missed: vec![],
        main_missed: false,
        skip_reason: None,
        now: due,
    };
    assert_eq!(db.claim_occurrence(&current, due, &claim).unwrap(), ClaimResult::Execute);
    assert_eq!(db.claim_occurrence(&current, due, &claim).unwrap(), ClaimResult::Stale);
    let rev = active(&db, &current).unwrap().unwrap();
    let action = &rev.plan.steps[0];
    let spec = action.command.as_ref().unwrap();
    let guard = || active(&db, &current)?.map(|_| ()).ok_or("未授权".to_string());
    let result = command::run_guarded(spec, &rev.proof[0], None, guard).await.unwrap();
    runner::check(action, &result).unwrap();
    assert!(!runner::finish(&current, 1, None, false, false).notify);
    db.conn
        .execute("UPDATE schedule_plan SET draft=approved,approved=NULL WHERE task=?", [id])
        .unwrap();
    assert!(command::run_guarded(spec, &rev.proof[0], None, guard).await.is_err());
}

#[cfg(desktop)]
#[tokio::test]
async fn real_python_exact_argv_and_changed_script() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("行情 测试.py");
    std::fs::write(&file, "print('OK latest')").unwrap();
    let mut spec = command::CommandSpec {
        program: if cfg!(windows) { "python" } else { "python3" }.into(),
        cwd: dir.path().to_string_lossy().into(),
        args: vec!["-I".into(), file.to_string_lossy().into()],
    };
    let proof = command::fingerprint(&spec, false).unwrap();
    assert_eq!(
        command::run_guarded(&spec, &proof, None, || Err("授权已撤销".into())).await.unwrap_err(),
        "授权已撤销"
    );
    let out = command::run_guarded(&spec, &proof, None, || Ok(())).await.unwrap();
    assert_eq!(out["stdout"].as_str().unwrap().trim(), "OK latest");
    std::fs::write(&file, "print('OK latest');exit(1)").unwrap();
    assert!(command::run_guarded(&spec, &proof, None, || Ok(()))
        .await
        .unwrap_err()
        .contains("变化"));
    assert!(command::run_guarded(
        &spec,
        &command::fingerprint(&spec, false).unwrap(),
        None,
        || Ok(())
    )
    .await
    .is_err());
    spec.args = vec!["-c".into(), "print(1)".into()];
    assert!(command::fingerprint(&spec, false).is_err());
}
