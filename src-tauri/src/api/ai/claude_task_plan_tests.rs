use super::*;
use serde_json::json;

fn call(activities: &mut ClaudeActivities, id: &str, name: &str, input: Value) {
    activities.consume(&json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","id":id,"name":name,"input":input}
    ]}}), 0);
}

fn receipt(call_id: &str, result: Value) -> Value {
    json!({"type":"user","parent_tool_use_id":null,"tool_use_result":result,"message":{"content":[
        {"type":"tool_result","tool_use_id":call_id,"content":"tool response"}
    ]}})
}

#[test]
fn test_claude_task_plan_tracks_confirmed_ids_across_turns() {
    let mut plan = ClaudeTaskPlan::default();
    let mut calls = ClaudeActivities::default();
    call(&mut calls, "c2", "TaskCreate", json!({"subject":"Other"}));
    call(&mut calls, "c1", "TaskCreate", json!({"subject":"Count"}));
    let created = receipt("c1", json!({"task":{"id":"1","subject":"Count","description":"Count task"}}));
    assert_eq!(plan.observe(&created, &calls).unwrap()[0].status, "pending");
    let mut second = receipt("c2", json!({"task":{"id":"2","subject":"Other"}}));
    second["parent_tool_use_id"] = json!("subagent");
    assert!(plan.observe(&second, &calls).is_none());
    second["parent_tool_use_id"] = Value::Null;
    assert_eq!(plan.observe(&second, &calls).unwrap().len(), 2);
    let mut calls = ClaudeActivities::default();
    for status in ["in_progress", "completed"] {
        call(&mut calls, "u", "TaskUpdate", json!({"taskId":"1","status":status}));
        let frame = receipt("u", json!({"success":true,"taskId":"1","updatedFields":["status"],"statusChange":{"to":status}}));
        let mut failed = frame.clone();
        failed["message"]["content"][0]["is_error"] = json!(true);
        assert!(plan.observe(&failed, &calls).is_none());
        let entries = plan.observe(&frame, &calls).unwrap();
        assert_eq!((&entries[0].content[..], &entries[0].status[..]), ("Count", status));
        assert_eq!(entries[1].status, "pending");
    }
    call(&mut calls, "r", "TaskUpdate", json!({"taskId":"1","subject":"New title"}));
    let entries = plan.observe(&receipt("r",json!({"success":true,"taskId":"1","updatedFields":["subject"]})), &calls).unwrap();
    assert_eq!((&entries[0].content[..], &entries[0].status[..]), ("New title","completed"));
    call(&mut calls, "d", "TaskUpdate", json!({"taskId":"1","status":"deleted"}));
    let remaining = plan.observe(&receipt("d",json!({"success":true,"taskId":"1","updatedFields":["status"]})), &calls).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].content, "Other");
}
