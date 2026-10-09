//! Background tasks Claude has started and not yet finished, so a respawn can
//! report them as cancelled before it kills the process that owned them.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::protocol::ProtocolMsg;

#[derive(Debug, Default)]
pub struct RunningTasks(HashMap<String, TaskInfo>);

#[derive(Debug)]
struct TaskInfo {
    title: String,
    parent_tool_id: Option<String>,
}

impl RunningTasks {
    /// Fold one Claude line into the set: `task_started` adds, `task_updated`
    /// renames, `task_notification` removes.
    pub fn observe(&mut self, msg: &ProtocolMsg) {
        let (Some(subtype), Some(id)) = (msg.task_subtype(), msg.task_id.as_deref()) else {
            return;
        };
        match subtype {
            "task_started" => {
                self.0.insert(
                    id.to_string(),
                    TaskInfo {
                        title: msg.description.clone().unwrap_or_default(),
                        parent_tool_id: msg.tool_use_id.clone(),
                    },
                );
            }
            "task_updated" => {
                if let Some(task) = self.0.get_mut(id)
                    && let Some(title) = msg
                        .patch
                        .as_ref()
                        .and_then(|p| p.get("description"))
                        .and_then(Value::as_str)
                {
                    task.title = title.to_string();
                }
            }
            "task_notification" => {
                self.0.remove(id);
            }
            _ => {}
        }
    }

    /// One `cancelled` task update per running task.
    pub fn cancelled_updates(&self, session_id: &str) -> Vec<Value> {
        self.0
            .iter()
            .map(|(id, task)| {
                json!({
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "task",
                        "taskId": id,
                        "parentToolCallId": task.parent_tool_id,
                        "title": task.title,
                        "state": "cancelled",
                    }
                })
            })
            .collect()
    }
}
