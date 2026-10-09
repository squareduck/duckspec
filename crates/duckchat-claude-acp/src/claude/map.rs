//! Claude stream-json lines → ACP dialect-profile `session/update` params.
//!
//! Shapes match what `duckchat::acp::map_update` already accepts from Grok
//! (`agent_message_chunk`, `agent_thought_chunk`, `tool_call` /
//! `tool_call_update`, `_meta.totalTokens`), plus the duckspec `task` update
//! for Claude's background tasks.

use serde_json::{Value, json};

use super::protocol::ProtocolMsg;

/// Map one Claude protocol message into zero or more profile `session/update`
/// **params** objects (not full JSON-RPC envelopes).
pub fn claude_line_to_updates(msg: &ProtocolMsg, session_id: &str) -> Vec<Value> {
    let mut updates = Vec::new();

    // Subagent output is represented only by its task's progress line.
    if msg.parent_tool_use_id.is_some() {
        return updates;
    }

    match msg.type_.as_str() {
        "system" => {
            if let Some(update) = task_update(msg, session_id) {
                updates.push(update);
            }
        }
        "stream_event" => {
            if let Some(event) = &msg.event
                && event.type_ == "content_block_delta"
                && let Some(delta) = &event.delta
            {
                match delta.type_.as_deref() {
                    Some("thinking_delta") => {
                        if let Some(thinking) = &delta.thinking
                            && !thinking.is_empty()
                        {
                            updates.push(agent_thought_chunk(session_id, thinking));
                        }
                    }
                    Some("text_delta") | None => {
                        if let Some(text) = &delta.text
                            && !text.is_empty()
                        {
                            updates.push(agent_message_chunk(session_id, text));
                        }
                    }
                    // signature_delta and other partials are not profile content.
                    _ => {}
                }
            }
        }
        "assistant" => {
            if let Some(body) = &msg.message {
                if let Some(usage) = &body.usage {
                    let input_t = usage.input_tokens
                        + usage.cache_read_input_tokens
                        + usage.cache_creation_input_tokens;
                    let total = input_t + usage.output_tokens;
                    if total > 0 {
                        updates.push(json!({
                            "sessionId": session_id,
                            "_meta": { "totalTokens": total }
                        }));
                    }
                }
                if let Some(content) = &body.content {
                    for block in content {
                        if block.type_ == "tool_use" {
                            let id = block.id.clone().unwrap_or_default();
                            let name = block.name.clone().unwrap_or_default();
                            let raw_input = block.input.clone().unwrap_or(json!({}));
                            updates.push(json!({
                                "sessionId": session_id,
                                "update": {
                                    "sessionUpdate": "tool_call",
                                    "toolCallId": id,
                                    "title": name,
                                    "status": "pending",
                                    "rawInput": raw_input,
                                }
                            }));
                        }
                    }
                }
            }
        }
        "tool_result" | "user" => {
            if let Some(body) = &msg.message
                && let Some(content) = &body.content
            {
                for block in content {
                    if block.type_ == "tool_result" {
                        let id = block.tool_use_id.clone().unwrap_or_default();
                        let output = block.content.as_ref().map_or(String::new(), |v| {
                            v.as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| v.to_string())
                        });
                        updates.push(json!({
                            "sessionId": session_id,
                            "update": {
                                "sessionUpdate": "tool_call_update",
                                "toolCallId": id,
                                "title": "",
                                "status": "completed",
                                "content": [{
                                    "type": "content",
                                    "content": { "type": "text", "text": output }
                                }]
                            }
                        }));
                    }
                }
            }
        }
        "result" => {
            // Context window capacity from modelUsage when present.
            if let Some(cw) = msg
                .model_usage
                .as_ref()
                .and_then(|mu| mu.as_object())
                .and_then(|mu| mu.values().next())
                .and_then(|v| v["contextWindow"].as_u64())
            {
                // Profile usage is totalTokens; fold window only if client cares
                // via handshake — emit totalTokens unchanged shape when we have
                // nothing else. Skip empty result-only window; host already has
                // model windows from initialize for Claude aliases.
                let _ = cw;
            }
        }
        _ => {}
    }

    updates
}

/// Map a `system` task line to a `task` update. Status folds as: `completed` →
/// `completed`, `failed` → `failed`, `stopped`/`killed`/`cancelled` →
/// `cancelled`. Fields a line does not carry are omitted.
fn task_update(msg: &ProtocolMsg, session_id: &str) -> Option<Value> {
    let task_id = msg.task_id.as_deref()?;
    let mut update = json!({ "sessionUpdate": "task", "taskId": task_id, "state": "running" });
    match msg.task_subtype()? {
        "task_started" => {
            update["parentToolCallId"] = json!(msg.tool_use_id);
            update["title"] = json!(msg.description);
        }
        "task_progress" => {
            let progress = msg.summary().or(msg.last_tool_name.as_deref())?;
            update["progress"] = json!(progress);
        }
        "task_updated" => {
            let description = msg.patch.as_ref()?.get("description")?.as_str()?;
            update["title"] = json!(description);
        }
        "task_notification" => {
            update["state"] = json!(match msg.status()? {
                "completed" => "completed",
                "failed" => "failed",
                "stopped" | "killed" | "cancelled" => "cancelled",
                _ => return None,
            });
            update["summary"] = json!(msg.summary());
        }
        _ => return None,
    }
    Some(json!({ "sessionId": session_id, "update": update }))
}

fn agent_message_chunk(session_id: &str, text: &str) -> Value {
    json!({
        "sessionId": session_id,
        "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {
                "type": "text",
                "text": text,
            }
        }
    })
}

fn agent_thought_chunk(session_id: &str, text: &str) -> Value {
    json!({
        "sessionId": session_id,
        "update": {
            "sessionUpdate": "agent_thought_chunk",
            "content": {
                "type": "text",
                "text": text,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @spec harness/claude Profile-compatible event emission: Assistant text from Claude surfaces as profile content updates
    #[test]
    fn assistant_text_maps_to_agent_message_chunk() {
        let line = r#"{
            "type": "stream_event",
            "event": {
                "type": "content_block_delta",
                "delta": { "type": "text_delta", "text": "hello" }
            }
        }"#;
        let msg: ProtocolMsg = serde_json::from_str(line).unwrap();
        let updates = claude_line_to_updates(&msg, "sess-1");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0]["update"]["sessionUpdate"], "agent_message_chunk");
        assert_eq!(updates[0]["update"]["content"]["text"], "hello");
        assert_eq!(updates[0]["sessionId"], "sess-1");
    }

    /// @spec harness/claude Profile-compatible event emission: Claude thinking surfaces as profile thought chunks
    #[test]
    fn claude_thinking_maps_to_agent_thought_chunk() {
        let line = r#"{
            "type": "stream_event",
            "event": {
                "type": "content_block_delta",
                "delta": { "type": "thinking_delta", "thinking": "let me reason" }
            }
        }"#;
        let msg: ProtocolMsg = serde_json::from_str(line).unwrap();
        let updates = claude_line_to_updates(&msg, "sess-1");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0]["update"]["sessionUpdate"], "agent_thought_chunk");
        assert_eq!(updates[0]["update"]["content"]["text"], "let me reason");
        assert_eq!(updates[0]["sessionId"], "sess-1");
    }

    fn lines_to_updates(lines: &[&str]) -> Vec<Vec<Value>> {
        lines
            .iter()
            .map(|line| {
                let msg: ProtocolMsg = serde_json::from_str(line).unwrap();
                claude_line_to_updates(&msg, "s")
            })
            .collect()
    }

    /// @spec harness/claude Profile-compatible event emission: Claude task lines surface as task updates across the task's life
    #[test]
    fn task_lines_map_to_task_updates_across_the_tasks_life() {
        let lines = [
            r#"{"type":"system","subtype":"task_started","task_id":"t1","tool_use_id":"call-1","description":"Run build","subagent_type":"general"}"#,
            r#"{"type":"system","subtype":"task_progress","task_id":"t1","summary":"compiling","last_tool_name":"Bash"}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"t1","status":"completed","summary":"built"}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"t2","status":"stopped","summary":"halted"}"#,
            r#"{"type":"system","subtype":"task_notification","task_id":"t3","status":"killed"}"#,
        ];
        let updates = lines_to_updates(&lines);
        let task = |i: usize| &updates[i][0]["update"];

        assert_eq!(task(0)["sessionUpdate"], "task");
        assert_eq!(task(0)["taskId"], "t1");
        assert_eq!(task(0)["state"], "running");
        assert_eq!(task(0)["title"], "Run build");
        assert_eq!(task(0)["parentToolCallId"], "call-1");

        assert_eq!(task(1)["state"], "running");
        assert_eq!(task(1)["progress"], "compiling");

        assert_eq!(task(2)["state"], "completed");
        assert_eq!(task(2)["summary"], "built");

        assert_eq!(task(3)["state"], "cancelled");
        assert_eq!(task(4)["state"], "cancelled");
    }

    /// @spec harness/claude Profile-compatible event emission: Subagent output is not emitted as main content
    #[test]
    fn subagent_output_is_not_emitted() {
        let lines = [
            r#"{"type":"stream_event","parent_tool_use_id":"call-1","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hi"}}}"#,
            r#"{"type":"stream_event","parent_tool_use_id":"call-1","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hmm"}}}"#,
            r#"{"type":"assistant","parent_tool_use_id":"call-1","message":{"content":[{"type":"tool_use","id":"c2","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","parent_tool_use_id":"call-1","message":{"content":[{"type":"tool_result","tool_use_id":"c2","content":"x"}]}}"#,
        ];
        for updates in lines_to_updates(&lines) {
            assert!(updates.is_empty(), "{updates:?}");
        }
    }

    /// @spec harness/claude Profile-compatible event emission: A Claude tool call surfaces as profile tool use then result
    #[test]
    fn tool_use_and_result_map_to_profile_pair() {
        let use_line = r#"{
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "id": "call-9",
                    "name": "Read",
                    "input": { "path": "a.rs" }
                }]
            }
        }"#;
        let result_line = r#"{
            "type": "user",
            "message": {
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call-9",
                    "content": "fn main() {}"
                }]
            }
        }"#;
        let use_msg: ProtocolMsg = serde_json::from_str(use_line).unwrap();
        let result_msg: ProtocolMsg = serde_json::from_str(result_line).unwrap();

        let use_u = claude_line_to_updates(&use_msg, "s");
        assert_eq!(use_u[0]["update"]["sessionUpdate"], "tool_call");
        assert_eq!(use_u[0]["update"]["toolCallId"], "call-9");
        assert_eq!(use_u[0]["update"]["title"], "Read");
        assert_eq!(use_u[0]["update"]["rawInput"]["path"], "a.rs");

        let res_u = claude_line_to_updates(&result_msg, "s");
        assert_eq!(res_u[0]["update"]["sessionUpdate"], "tool_call_update");
        assert_eq!(res_u[0]["update"]["status"], "completed");
        assert_eq!(res_u[0]["update"]["toolCallId"], "call-9");
        assert_eq!(
            res_u[0]["update"]["content"][0]["content"]["text"],
            "fn main() {}"
        );
    }
}
