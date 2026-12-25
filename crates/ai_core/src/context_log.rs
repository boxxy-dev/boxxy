//! Readable `BOXXY_DEBUG_CONTEXT=1` logs: of every request only what was not sent before.

use crate::hook::redact_debug_blobs;
use parking_lot::Mutex;
use rig::completion::Message;
use rig::message::{AssistantContent, ToolResultContent, UserContent};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, LazyLock};

const MAX_CONVERSATIONS: usize = 64;
/// More than one, because a `/btw` question leaves the conversation where it was.
const MAX_REQUESTS: usize = 8;

type Log = Arc<Mutex<ContextLog>>;

/// Agents are rebuilt when their settings change, but their conversation goes on.
static CONVERSATIONS: LazyLock<Mutex<VecDeque<(String, Log)>>> = LazyLock::new(Mutex::default);

/// What the log already shows of one conversation.
#[derive(Debug, Default)]
pub(crate) struct ContextLog {
    system: Option<String>,
    tools: Option<String>,
    /// Hashes of the messages of the latest requests.
    requests: VecDeque<Vec<u64>>,
}

pub(crate) fn conversation(key: &str) -> Log {
    let mut all = CONVERSATIONS.lock();
    if let Some((_, log)) = all.iter().find(|(k, _)| k == key) {
        return log.clone();
    }
    if all.len() == MAX_CONVERSATIONS {
        all.pop_front();
    }
    let log = Log::default();
    all.push_back((key.to_string(), log.clone()));
    log
}

impl ContextLog {
    /// Describes the next request, and remembers it. `messages` ends with the prompt.
    pub(crate) fn request(&mut self, system: &str, tools: &str, messages: &[&Message]) -> String {
        let mut out = String::new();
        if !tools.is_empty() {
            if self.tools.as_deref() == Some(tools) {
                out.push_str("TOOLS: unchanged\n");
            } else {
                let _ = writeln!(out, "{tools}");
                self.tools = Some(tools.to_string());
            }
        }
        match self.system.as_deref() {
            None => {
                let _ = writeln!(out, "SYSTEM PROMPT:\n{system}");
            }
            Some(old) if old == system => out.push_str("SYSTEM PROMPT: unchanged\n"),
            Some(old) => push_changed_lines(&mut out, old, system),
        }
        if self.system.as_deref() != Some(system) {
            self.system = Some(system.to_string());
        }

        let hashes: Vec<u64> = messages.iter().map(|m| hash(m)).collect();
        let sent = self
            .requests
            .iter()
            .map(|old| old.iter().zip(&hashes).take_while(|(a, b)| a == b).count())
            .max()
            .unwrap_or(0);
        let _ = writeln!(
            out,
            "MESSAGES: {}, of which the first {sent} were sent before",
            messages.len()
        );
        for message in &messages[sent..] {
            push_message(&mut out, message);
        }
        if self.requests.len() == MAX_REQUESTS {
            self.requests.pop_front();
        }
        self.requests.push_back(hashes);
        out
    }
}

fn hash(message: &Message) -> u64 {
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(message)
        .unwrap_or_default()
        .hash(&mut hasher);
    hasher.finish()
}

/// Everything between the first and the last line that differ.
fn push_changed_lines(out: &mut String, old: &str, new: &str) {
    let (old, new): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let _ = writeln!(
        out,
        "SYSTEM PROMPT: CHANGED at line {} of {}",
        start + 1,
        new.len()
    );
    for line in &old[start..old.len() - end] {
        let _ = writeln!(out, "- {line}");
    }
    for line in &new[start..new.len() - end] {
        let _ = writeln!(out, "+ {line}");
    }
}

fn push_message(out: &mut String, message: &Message) {
    match message {
        Message::System { content } => push_part(out, "SYSTEM", content),
        Message::User { content } => {
            for part in content {
                match part {
                    UserContent::Text(text) => push_part(out, "USER PROMPT", &text.text),
                    UserContent::ToolResult(result) => {
                        let error = if result.is_error { " (error)" } else { "" };
                        let mut body = String::new();
                        for part in &result.content {
                            push_tool_result(&mut body, part);
                        }
                        push_part(out, &format!("TOOL RESULT {}{error}", result.name), &body);
                    }
                    UserContent::Image(_) => push_part(out, "USER IMAGE", ""),
                    UserContent::Audio(_) => push_part(out, "USER AUDIO", ""),
                    UserContent::Video(_) => push_part(out, "USER VIDEO", ""),
                    UserContent::Document(_) => push_part(out, "USER DOCUMENT", ""),
                }
            }
        }
        Message::Assistant(message) => {
            for part in &message.content {
                match part {
                    AssistantContent::Text(text) => push_part(out, "ASSISTANT", &text.text),
                    AssistantContent::ToolCall(call) => {
                        let args = Value::Object(call.function.arguments.clone()).to_string();
                        let args = call.function.invalid_arguments.as_deref().unwrap_or(&args);
                        push_part(
                            out,
                            &format!("ASSISTANT CALLS {}", call.function.name),
                            args,
                        );
                    }
                    AssistantContent::Reasoning(reasoning) if !reasoning.text.is_empty() => {
                        push_part(out, "ASSISTANT THINKS", &reasoning.text);
                    }
                    AssistantContent::Image(_) => push_part(out, "ASSISTANT IMAGE", ""),
                    // Encrypted reasoning and other items only the provider can read.
                    _ => {}
                }
            }
        }
    }
}

fn push_part(out: &mut String, label: &str, body: &str) {
    let body = redact_debug_blobs(body.trim_end());
    let _ = writeln!(out, "\n--- {label} ---");
    if !body.is_empty() {
        let _ = writeln!(out, "{body}");
    }
}

/// One line per field, with the real line breaks of its text.
fn push_tool_result(out: &mut String, part: &ToolResultContent) {
    match part {
        ToolResultContent::Text(text) => {
            let _ = writeln!(out, "{}", text.text);
        }
        ToolResultContent::Image(_) => out.push_str("[image]\n"),
        ToolResultContent::Json {
            value: Value::Object(fields),
        } => {
            for (name, value) in fields {
                let _ = match value {
                    Value::String(text) if text.trim_end().contains('\n') => {
                        writeln!(out, "{name}:\n{}", text.trim_end())
                    }
                    Value::String(text) => writeln!(out, "{name}: {}", text.trim_end()),
                    other => writeln!(out, "{name}: {other}"),
                };
            }
        }
        ToolResultContent::Json {
            value: Value::String(text),
        } => {
            let _ = writeln!(out, "{text}");
        }
        ToolResultContent::Json { value } => {
            let _ = writeln!(out, "{value}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn messages(json: Value) -> Vec<Message> {
        serde_json::from_value(json).expect("messages")
    }

    fn refs(messages: &[Message]) -> Vec<&Message> {
        messages.iter().collect()
    }

    #[test]
    fn a_request_shows_only_what_was_not_sent_before() {
        let mut log = ContextLog::default();
        let mut chat = vec![Message::user("run it\n\nCWD: `/site`")];
        let first = log.request("be nice", "TOOLS: 2 tools", &refs(&chat));
        assert_eq!(
            first,
            "TOOLS: 2 tools\nSYSTEM PROMPT:\nbe nice\n\
             MESSAGES: 1, of which the first 0 were sent before\n\
             \n--- USER PROMPT ---\nrun it\n\nCWD: `/site`\n"
        );

        chat.push(Message::assistant("On it."));
        chat.push(Message::user("thanks"));
        let second = log.request("be nice", "TOOLS: 2 tools", &refs(&chat));
        assert_eq!(
            second,
            "TOOLS: unchanged\nSYSTEM PROMPT: unchanged\n\
             MESSAGES: 3, of which the first 1 were sent before\n\
             \n--- ASSISTANT ---\nOn it.\n\n--- USER PROMPT ---\nthanks\n"
        );

        // A side question does not make the conversation new again.
        let mut aside = chat[..2].to_vec();
        aside.push(Message::user("by the way"));
        log.request("be nice", "TOOLS: 2 tools", &refs(&aside));
        chat.push(Message::assistant("Bye."));
        let third = log.request("be nice", "TOOLS: 3 tools", &refs(&chat));
        assert!(third.starts_with("TOOLS: 3 tools\n"), "{third}");
        assert!(
            third.contains("MESSAGES: 4, of which the first 3 "),
            "{third}"
        );

        // A rewritten message shows again, with all that follows.
        chat[0] = Message::user("run it");
        let fourth = log.request("be nice", "TOOLS: 3 tools", &refs(&chat));
        assert!(fourth.contains("the first 0 were sent before"), "{fourth}");
    }

    #[test]
    fn a_changed_system_prompt_shows_the_lines_that_differ() {
        let mut log = ContextLog::default();
        log.request("a\nb\nc\nd", "", &[]);
        let changed = log.request("a\nB\nX\nc\nd", "", &[]);
        assert!(
            changed.starts_with("SYSTEM PROMPT: CHANGED at line 2 of 5\n- b\n+ B\n+ X\nMESSAGES"),
            "{changed}"
        );
        for shorter in ["a", "a\na\na", ""] {
            log.request(shorter, "", &[]);
        }
    }

    #[test]
    fn tool_steps_are_readable_and_leave_out_what_only_the_provider_reads() {
        let chat = messages(json!([
            {"role": "assistant", "content": [
                {"type": "reasoning", "text": "", "native": null},
                {"type": "toolcall", "id": {"provider": "call_1"},
                 "function": {"name": "sys_shell_exec", "arguments": {"command": "ls"}}}
            ]},
            {"role": "user", "content": [
                {"type": "toolresult", "call": {"provider": "call_1"}, "name": "sys_shell_exec",
                 "content": [{"type": "json", "value": {"output": "a\nb\n", "exit_code": 0}}]}
            ]}
        ]));
        let out = ContextLog::default().request("", "", &refs(&chat));
        let steps = out.split_once("sent before\n").expect("steps").1;
        assert!(
            steps.starts_with("\n--- ASSISTANT CALLS sys_shell_exec ---\n{\"command\":\"ls\"}\n"),
            "{steps}"
        );
        assert!(
            steps.contains("--- TOOL RESULT sys_shell_exec ---\n"),
            "{steps}"
        );
        assert!(steps.contains("output:\na\nb\n"), "{steps}");
        assert!(steps.contains("exit_code: 0\n"), "{steps}");
        assert!(!out.contains("call_1") && !out.contains("THINKS"), "{out}");
    }

    #[test]
    fn a_conversation_is_found_again_by_its_key() {
        let log = conversation("context-log-test");
        log.lock().request("sys", "", &[]);
        let again = conversation("context-log-test")
            .lock()
            .request("sys", "", &[]);
        assert!(again.starts_with("SYSTEM PROMPT: unchanged"), "{again}");
    }
}
