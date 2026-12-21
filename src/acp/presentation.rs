//! Stable UI-facing ACP capabilities, errors and file changes.
use serde_json::{Value, json};

pub fn capabilities(raw: &Value, options: &Value) -> Value {
    use super::protocol::NegotiatedInit;
    let init = match raw["protocolVersion"].as_u64() {
        Some(1) => serde_json::from_value(raw.clone())
            .ok()
            .and_then(|r| NegotiatedInit::from_v1(&r).ok()),
        Some(2) => serde_json::from_value(raw.clone())
            .ok()
            .and_then(|r| NegotiatedInit::from_v2(&r).ok()),
        _ => None,
    };
    let option = |category: &str| {
        options
            .as_array()
            .is_some_and(|list| list.iter().any(|o| o["category"] == category))
    };
    json!({
        "known": init.is_some(),
        "steer": init.as_ref().map(|i| i.protocol_version == 2),
        "resume": init.as_ref().map(|i| i.supports_load || i.supports_resume),
        "quota": init.as_ref().map(|i| i.supports_quota),
        "model": option("model"), "thought_level": option("thought_level"), "mode": option("mode"),
        "queue": true, "notify": true
    })
}

pub fn error_code(message: &str) -> Option<&'static str> {
    if message.contains("Codex rejected thread/resume:")
        && message.contains("no rollout found for thread id")
    {
        Some("session_history_missing")
    } else {
        None
    }
}

pub fn error_message(message: &str) -> &str {
    match error_code(message) {
        Some("session_history_missing") => {
            "当前 Agent 配置目录找不到这条会话的历史记录，无法继续原会话。"
        }
        _ => message,
    }
}

/// Merge partial tool updates and repair legacy shell snapshots before serialization.
pub fn normalize_tool(event: &mut Value, previous: &Value) {
    for field in ["name", "input", "output"] {
        if event[field].is_null() || (field == "name" && event[field] == "") {
            event[field] = previous[field].clone();
        }
    }
    if previous["name"] == "bash"
        && previous["input"].is_null()
        && event["input"].is_null()
        && let Some(command) = event["name"].as_str().filter(|name| *name != "bash")
    {
        event["input"] = json!({"command":command});
        event["name"] = json!("bash");
    }
    event["file_changes"] = json!(file_changes(event));
}

pub fn file_changes(tool: &Value) -> Vec<Value> {
    if tool["complete"] != true || tool["is_error"] == true {
        return vec![];
    }
    let input = &tool["input"];
    let output = &tool["output"];
    let change = |path: &str, kind: &str, format: &str, text: &str, destination: Option<&str>| {
        json!({"path":path,"kind":kind,"format":if format == "numbered" { "unified" } else { format },"text":text,"destination":destination,
            "lines":diff_lines(text, format)})
    };
    match tool["name"].as_str() {
        Some("fileChange") => input["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let kind = c["kind"]
                    .as_str()
                    .or_else(|| c["kind"]["type"].as_str())
                    .unwrap_or("modify");
                let destination = c["kind"]["move_path"].as_str();
                Some(change(
                    c["path"].as_str()?,
                    kind,
                    if matches!(kind, "add" | "delete") {
                        kind
                    } else {
                        "unified"
                    },
                    c["diff"].as_str()?,
                    destination,
                ))
            })
            .collect(),
        Some("edit") => {
            let Some(path) = input["path"].as_str() else {
                return vec![];
            };
            let details = &output["details"];
            let Some(diff) = details["patch"]
                .as_str()
                .filter(|s| s.lines().any(|l| l.starts_with("@@ ")))
                .or_else(|| details["diff"].as_str())
            else {
                return vec![];
            };
            let format = if diff.lines().any(|l| l.starts_with("@@ ")) {
                "unified"
            } else {
                "numbered"
            };
            vec![change(path, "modify", format, diff, None)]
        }
        Some("write") => match (input["path"].as_str(), input["content"].as_str()) {
            (Some(path), Some(content)) => vec![change(path, "write", "write", content, None)],
            _ => vec![],
        },
        _ => vec![],
    }
}

fn diff_lines(text: &str, format: &str) -> Vec<Value> {
    let (mut old, mut next, mut old_end, mut next_end, mut offset) = (0i64, 0i64, 0i64, 0i64, 0i64);
    text.lines().enumerate().map(|(i,line)| {
        let n = i + 1;
        match format {
            "write" => return json!({"text":line,"next":n}),
            "add" => return json!({"text":format!("+{line}"),"next":n,"kind":"add"}),
            "delete" => return json!({"text":format!("-{line}"),"old":n,"kind":"delete"}),
            "numbered" => {
                if let Some(sign) = line.chars().next().filter(|c| matches!(c, '+' | '-' | ' '))
                    && let Some((number, content)) = line[1..].trim_start().split_once(' ')
                    && let Ok(number) = number.parse::<i64>() {
                    return match sign {
                        '+' => {offset += 1; json!({"text":format!("+{content}"),"next":number,"kind":"add"})},
                        '-' => {offset -= 1; json!({"text":format!("-{content}"),"old":number,"kind":"delete"})},
                        _ => json!({"text":format!(" {content}"),"old":number,"next":number.saturating_add(offset)}),
                    };
                }
            }
            _ => {
                if let Some(header) = line.strip_prefix("@@ -")
                    && let Some((left,right)) = header.split_once(" +")
                    && let Some((right,_)) = right.split_once(" @@") {
                    let range = |s: &str| -> Option<(i64,i64)> {
                        let (start,count) = s.split_once(',').unwrap_or((s,"1"));
                        Some((start.parse().ok()?, count.parse().ok()?))
                    };
                    if let (Some((a,b)),Some((c,d))) = (range(left),range(right)) {
                        old=a; old_end=a.saturating_add(b); next=c; next_end=c.saturating_add(d);
                        return json!({"text":line,"kind":"hunk"});
                    }
                }
                if line.starts_with('+') && next < next_end {
                    let result=json!({"text":line,"next":next,"kind":"add"}); next+=1; return result;
                }
                if line.starts_with('-') && old < old_end {
                    let result=json!({"text":line,"old":old,"kind":"delete"}); old+=1; return result;
                }
                if line.starts_with(' ') && old < old_end && next < next_end {
                    let result=json!({"text":line,"old":old,"next":next}); old+=1; next+=1; return result;
                }
            }
        }
        json!({"text":line})
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_tool_events_preserve_input_and_normalize_complete_results() {
        let first = json!({"name":"edit","input":{"path":"a.rs"},"complete":false});
        let mut next = json!({"name":"edit","output":{"details":{"diff":"-  7 old\n+  7 new"}},"complete":true});
        normalize_tool(&mut next, &first);
        assert_eq!(next["file_changes"][0]["path"], "a.rs");
        assert_eq!(next["file_changes"][0]["lines"][1]["next"], 7);
        assert_eq!(next["file_changes"][0]["format"], "unified");
        next["is_error"] = json!(true);
        assert!(file_changes(&next).is_empty());
        let mut shell = json!({"name":"printf legacy","complete":false});
        normalize_tool(&mut shell, &json!({"name":"bash"}));
        assert_eq!(shell["name"], "bash");
        assert_eq!(shell["input"]["command"], "printf legacy");
        let mut finished = json!({"name":"bash","complete":true});
        normalize_tool(&mut finished, &shell);
        assert_eq!(finished["input"]["command"], "printf legacy");
    }

    #[test]
    fn unknown_capabilities_are_not_inferred_from_provider() {
        let caps = capabilities(&Value::Null, &json!([]));
        assert_eq!(caps["known"], false);
        assert_eq!(caps["steer"], Value::Null);
        assert_eq!(caps["queue"], true);
        assert_eq!(error_message("other error"), "other error");
    }

    #[test]
    fn normalizes_numbered_and_unified_changes() {
        let numbered = diff_lines("- 2 old\n+ 2 new\n  3 context", "numbered");
        assert_eq!(numbered[0]["old"], 2);
        assert_eq!(numbered[1]["next"], 2);
        assert_eq!(numbered[2]["next"], 3);
        let unified = diff_lines("@@ -2 +2 @@\n-old\n+new", "unified");
        assert_eq!(unified[1]["old"], 2);
        assert_eq!(unified[2]["next"], 2);
        assert_eq!(
            error_code("Codex rejected thread/resume: no rollout found for thread id"),
            Some("session_history_missing")
        );
    }
}
