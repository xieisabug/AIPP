use super::{message_content_blocks, AcpPlanEntryPayload, ClaudeActivities};
use serde_json::Value;

/// Claude assigns the task ID on creation. Tool-use IDs only identify one call.
#[derive(Default)]
pub(super) struct ClaudeTaskPlan {
    tasks: Vec<(String, AcpPlanEntryPayload)>,
}

impl ClaudeTaskPlan {
    pub(super) fn observe(&mut self, frame: &Value, activities: &ClaudeActivities) -> Option<Vec<AcpPlanEntryPayload>> {
        if frame["type"] != "user" || !frame["parent_tool_use_id"].is_null() { return None; }
        let result = frame.get("tool_use_result")?;
        // The CLI attaches one structured result to the envelope. Only match it
        // to an unambiguous tool_result, including when results arrive out of order.
        let mut blocks = message_content_blocks(frame).iter().filter(|b| b["type"] == "tool_result");
        let block = blocks.next()?;
        if blocks.next().is_some() || block["is_error"] == true { return None; }
        let call = activities.items.get(block["tool_use_id"].as_str()?)?;
        match call["metadata"]["tool"].as_str()? {
            "TaskCreate" => {
                let task = &result["task"];
                let id = task["id"].as_str()?;
                let subject = task["subject"].as_str()?;
                if self.tasks.iter().any(|(known, _)| known == id) { return None; }
                self.tasks.push((id.into(), AcpPlanEntryPayload {
                    content: subject.into(), priority: "medium".into(), status: "pending".into(),
                }));
            }
            "TaskUpdate" => {
                let id = result["taskId"].as_str()?;
                let input = &call["input"];
                if result["success"] != true || input["taskId"] != id { return None; }
                let changed = |field: &str| result["updatedFields"].as_array().is_some_and(|v| v.iter().any(|f| f == field));
                let status = result.pointer("/statusChange/to").and_then(Value::as_str)
                    .or_else(|| input["status"].as_str().filter(|_| changed("status")));
                let index = self.tasks.iter().position(|(known, _)| known == id);
                if status == Some("deleted") || input["status"] == "deleted" {
                    self.tasks.remove(index?);
                } else {
                    let subject = input["subject"].as_str().filter(|_| changed("subject"));
                    let status = status.filter(|s| matches!(*s, "pending" | "in_progress" | "completed"));
                    if status.is_none() && subject.is_none() { return None; }
                    if let Some(index) = index {
                        let entry = &mut self.tasks[index].1;
                        if let Some(subject) = subject { entry.content = subject.into(); }
                        if let Some(status) = status { entry.status = status.into(); }
                    } else {
                        // A resumed CLI can update a task created before this process.
                        self.tasks.push((id.into(), AcpPlanEntryPayload {
                            content: subject.map(str::to_owned).unwrap_or_else(|| format!("任务 #{id}")),
                            priority: "medium".into(), status: status?.into(),
                        }));
                    }
                }
            }
            _ => return None,
        }
        Some(self.tasks.iter().map(|(_, entry)| entry.clone()).collect())
    }
}

#[cfg(test)]
#[path = "claude_task_plan_tests.rs"]
mod tests;
