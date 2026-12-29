//! Read-only enforcement for ACP `session/request_permission` prompts.
use serde_json::Value;

const READ_TOOL_KINDS: &[&str] = &["read", "search", "think", "fetch"];
const MUTATING_TOOL_KINDS: &[&str] = &["edit", "delete", "move", "execute"];

/// Whether Difly's read-only drawer may approve this permission request.
pub fn permission_is_read_only(params: &Value) -> bool {
    if let Some(subject) = params.get("subject").filter(|s| !s.is_null()) {
        match subject.get("type").and_then(|t| t.as_str()) {
            Some("tool_call") => {
                if let Some(tool) = subject.get("toolCall").and_then(|t| t.as_object()) {
                    if let Some(kind) = tool.get("kind").and_then(|k| k.as_str()) {
                        if MUTATING_TOOL_KINDS.contains(&kind) {
                            return false;
                        }
                        if READ_TOOL_KINDS.contains(&kind) {
                            return true;
                        }
                    }
                    if let Some(name) = tool.get("name").and_then(|n| n.as_str()) {
                        return is_read_tool_name(name);
                    }
                }
            }
            Some("command") => {
                if let Some(cmd) = subject.get("command").and_then(|c| c.as_str()) {
                    return is_read_only_shell_command(cmd);
                }
            }
            _ => {}
        }
    }
    let title = params
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    let description = params
        .get("description")
        .and_then(|t| t.as_str())
        .unwrap_or_default();
    let blob = format!("{title} {description}").to_lowercase();
    if contains_mutating_language(&blob) {
        return false;
    }
    if blob.contains("read")
        || blob.contains("inspect")
        || blob.contains("view")
        || blob.contains("list ")
    {
        return true;
    }
    false
}

/// Build a JSON-RPC result for `session/request_permission`.
pub fn permission_response(params: &Value, allow: bool) -> Value {
    let target_kind = if allow { "allow_once" } else { "reject_once" };
    let options = params
        .get("options")
        .and_then(|o| o.as_array())
        .cloned()
        .unwrap_or_default();
    let option = options.iter().find(|option| {
        option
            .get("kind")
            .and_then(|k| k.as_str())
            .is_some_and(|kind| kind == target_kind)
    });
    if let Some(option) = option {
        let option_id = option
            .get("optionId")
            .cloned()
            .unwrap_or(Value::String("reject-once".into()));
        serde_json::json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            }
        })
    } else {
        serde_json::json!({
            "outcome": { "outcome": "cancelled" }
        })
    }
}

fn is_read_tool_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let readish = [
        "read", "grep", "rg", "search", "glob", "list", "ls", "cat", "head", "tail", "stat",
        "diff", "show", "inspect", "view", "fetch",
    ];
    let writeish = [
        "write", "edit", "patch", "apply", "delete", "remove", "create", "mkdir", "rename", "move",
        "shell", "run", "execute", "bash", "terminal",
    ];
    if writeish.iter().any(|w| name.contains(w)) {
        return false;
    }
    readish.iter().any(|r| name.contains(r))
}

fn is_read_only_shell_command(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }
    if contains_mutating_language(&trimmed.to_ascii_lowercase()) {
        return false;
    }
    let mut words = trimmed.split_whitespace();
    let base = words.next().unwrap_or_default();
    let base = base.rsplit('/').next().unwrap_or(base);
    match base {
        "cat" | "head" | "tail" | "less" | "more" | "wc" | "file" | "stat" | "ls" | "find"
        | "grep" | "rg" | "git" | "echo" | "pwd" | "test" | "[" => {
            if base == "git" {
                return words.next().is_some_and(|sub| {
                    matches!(
                        sub,
                        "show" | "diff" | "log" | "status" | "grep" | "rev-parse"
                    )
                });
            }
            if base == "find" && trimmed.contains("-delete") {
                return false;
            }
            true
        }
        _ => false,
    }
}

fn contains_mutating_language(blob: &str) -> bool {
    [
        "write",
        "edit",
        "patch",
        "apply patch",
        "delete",
        "remove",
        "create file",
        "overwrite",
        "truncate",
        "chmod",
        "chown",
        "mv ",
        "cp ",
        "rm ",
        "cargo ",
        "npm ",
        "yarn ",
        "pnpm ",
        "git commit",
        "git add",
        "git push",
        "git merge",
        "git checkout",
        "sed -i",
        "tee ",
        "> ",
        ">> ",
    ]
    .iter()
    .any(|needle| blob.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn allows_read_tool_kind() {
        let params = json!({
            "title": "Read file",
            "options": [{"optionId":"a","kind":"allow_once"},{"optionId":"r","kind":"reject_once"}],
            "subject": {
                "type": "tool_call",
                "toolCall": { "kind": "read", "name": "read_file" }
            }
        });
        assert!(permission_is_read_only(&params));
    }

    #[test]
    fn denies_edit_tool_kind() {
        let params = json!({
            "title": "Edit",
            "options": [{"optionId":"a","kind":"allow_once"},{"optionId":"r","kind":"reject_once"}],
            "subject": {
                "type": "tool_call",
                "toolCall": { "kind": "edit", "name": "write_file" }
            }
        });
        assert!(!permission_is_read_only(&params));
    }

    #[test]
    fn allows_read_only_shell() {
        let params = json!({
            "title": "Run command",
            "options": [{"optionId":"a","kind":"allow_once"},{"optionId":"r","kind":"reject_once"}],
            "subject": { "type": "command", "command": "git show HEAD:README.md", "cwd": "/tmp" }
        });
        assert!(permission_is_read_only(&params));
    }

    #[test]
    fn denies_mutating_shell() {
        let params = json!({
            "title": "Run tests",
            "options": [{"optionId":"a","kind":"allow_once"},{"optionId":"r","kind":"reject_once"}],
            "subject": { "type": "command", "command": "cargo test", "cwd": "/tmp" }
        });
        assert!(!permission_is_read_only(&params));
    }

    #[test]
    fn response_selects_matching_option_kind() {
        let params = json!({
            "options": [
                {"optionId":"allow","kind":"allow_once"},
                {"optionId":"reject","kind":"reject_once"}
            ]
        });
        let allow = permission_response(&params, true);
        assert_eq!(allow["outcome"]["optionId"], "allow");
        let deny = permission_response(&params, false);
        assert_eq!(deny["outcome"]["optionId"], "reject");
    }
}
