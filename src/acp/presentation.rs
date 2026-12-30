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

pub(crate) fn probe_failure(error: &str) -> Value {
    let lower = error.to_ascii_lowercase();
    let (stage, failed, protocol) = if lower.starts_with("session_new:") {
        (
            "initialize",
            "session_new",
            if lower.starts_with("session_new:v2") {
                Some(2)
            } else {
                Some(1)
            },
        )
    } else if lower.starts_with("initialize") {
        ("command", "initialize", None)
    } else {
        ("registered", "command", None)
    };
    let (reason, next_step) = if lower.contains("authentication required")
        || lower.contains("unauthorized")
        || lower.contains("not authenticated")
    {
        (
            "authentication",
            "请按 Agent 的登录方式完成外部认证，再重新检测。",
        )
    } else if lower.contains("unsupported protocol")
        || lower.contains("unsupported_protocol_version")
        || lower.contains("protocol version mismatch")
    {
        (
            "protocol",
            "检查 Agent 支持的 ACP 版本和适配器版本，再重新检测。",
        )
    } else if lower.contains("timed out") || lower.contains("timeout") {
        ("timeout", "检测超时，检查启动命令和网络后重试。")
    } else if lower.contains("directory unavailable") || lower.contains("working directory") {
        ("directory", "请重新选择可用的工作目录。")
    } else if failed == "command"
        && (lower.contains("permission denied") || lower.contains("os error 13"))
    {
        ("not_executable", "请检查命令的执行权限。")
    } else if failed == "command"
        && (lower.contains("no such file") || lower.contains("os error 2"))
    {
        ("command_missing", "请检查命令路径或 PATH。")
    } else if lower.contains("invalid params")
        || lower.contains("invalid argument")
        || lower.contains("unknown argument")
    {
        ("arguments", "请检查启动参数的顺序与选项，再重新检测。")
    } else {
        ("unknown", "检查命令、参数、目录和登录状态后重新检测。")
    };
    let mut diagnostic = json!({"stage":stage,"failure_stage":failed,"reason":reason,"next_step":next_step,"protocol":protocol});
    if reason == "arguments"
        && let Some(index) = lower
            .split_once("\"argument_index\"")
            .and_then(|(_, tail)| {
                tail.trim_start_matches(|c: char| c == ':' || c.is_ascii_whitespace())
                    .split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse::<usize>()
                    .ok()
            })
    {
        diagnostic["argument_index"] = json!(index);
    }
    diagnostic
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
    merge_tool(event, previous);
    event["file_changes"] = json!(file_changes(event));
}

pub(crate) fn merge_tool(event: &mut Value, previous: &Value) {
    for field in ["name", "input", "output"] {
        let missing = event[field].is_null() || (field == "name" && event[field] == "");
        let prev_present = !(previous[field].is_null() || field == "name" && previous[field] == "");
        if missing && prev_present {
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
    if event["name"].is_null() {
        event["name"] = json!("");
    }
}

// Task diffs retain full ACP versions for composition; chat stores only the per-call diff.
pub(crate) fn task_file_changes(tool: &Value) -> Vec<Value> {
    if tool["complete"] != true || tool["is_error"] == true {
        return Vec::new();
    }
    let mut changes = Vec::new();
    if let Some(items) = tool["output"].as_array() {
        for item in items {
            if item["type"] != "diff" || !item["path"].is_string() || !item["newText"].is_string() {
                continue;
            }
            if item["oldText"] != item["newText"] {
                changes.push(json!({
                    "path": item["path"], "oldText": item["oldText"], "newText": item["newText"],
                    "kind": if item["oldText"].is_null() { "add" } else { "modify" },
                    "format": "acp", "text": ""
                }));
            }
        }
    }
    if changes.is_empty() {
        changes = file_changes(tool);
        for change in &mut changes {
            change.as_object_mut().unwrap().remove("lines");
        }
    }
    changes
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
    let mut changes: Vec<Value> = match tool["name"].as_str() {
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
        Some("edit") if !output.is_array() => {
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
    };
    if changes.is_empty()
        && let Some(items) = output.as_array()
    {
        for item in items {
            if item["type"] != "diff" {
                continue;
            }
            let Some(path) = item["path"].as_str() else {
                continue;
            };
            let Some(new_text) = item["newText"].as_str() else {
                continue;
            };
            match item["oldText"].as_str() {
                None => changes.push(change(path, "add", "add", new_text, None)),
                Some(old_text) if old_text == new_text => {}
                Some(old_text) if new_text.is_empty() => {
                    changes.push(change(path, "delete", "delete", old_text, None));
                }
                Some(old_text) => {
                    let diff = unified_diff(old_text, new_text);
                    changes.push(change(path, "modify", "unified", &diff, None));
                }
            }
        }
    }
    changes
}

fn unified_diff(old_text: &str, new_text: &str) -> String {
    #[derive(Clone, Copy)]
    enum Op<'a> {
        Context(&'a str),
        Delete(&'a str),
        Add(&'a str),
    }

    let old: Vec<&str> = old_text.lines().collect();
    let new: Vec<&str> = new_text.lines().collect();
    let prefix = old
        .iter()
        .zip(new.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let max_suffix = (old.len() - prefix).min(new.len() - prefix);
    let suffix = (0..max_suffix)
        .take_while(|i| old[old.len() - 1 - i] == new[new.len() - 1 - i])
        .count();
    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for &line in &old[..prefix] {
        ops.push(Op::Context(line));
    }
    let m = old_mid.len();
    let n = new_mid.len();
    if m.saturating_mul(n) <= 250_000 {
        let mut dp = vec![0usize; (m + 1) * (n + 1)];
        let stride = n + 1;
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * stride + j] = if old_mid[i] == new_mid[j] {
                    dp[(i + 1) * stride + (j + 1)] + 1
                } else {
                    dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                ops.push(Op::Context(old_mid[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
                ops.push(Op::Delete(old_mid[i]));
                i += 1;
            } else {
                ops.push(Op::Add(new_mid[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(Op::Delete(old_mid[i]));
            i += 1;
        }
        while j < n {
            ops.push(Op::Add(new_mid[j]));
            j += 1;
        }
    } else {
        for &line in old_mid {
            ops.push(Op::Delete(line));
        }
        for &line in new_mid {
            ops.push(Op::Add(line));
        }
    }
    for &line in &old[old.len() - suffix..] {
        ops.push(Op::Context(line));
    }

    // Track 1-based line coordinates before each op and group changed indices with 3 context lines.
    let mut coords = Vec::with_capacity(ops.len());
    let (mut old_line, mut new_line) = (1usize, 1usize);
    let mut changed = Vec::new();
    for (idx, op) in ops.iter().enumerate() {
        coords.push((old_line, new_line));
        match op {
            Op::Context(_) => {
                old_line += 1;
                new_line += 1;
            }
            Op::Delete(_) => {
                changed.push(idx);
                old_line += 1;
            }
            Op::Add(_) => {
                changed.push(idx);
                new_line += 1;
            }
        }
    }
    if changed.is_empty() {
        return String::new();
    }
    const CONTEXT: usize = 3;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for idx in changed {
        let start = idx.saturating_sub(CONTEXT);
        let end = (idx + CONTEXT + 1).min(ops.len());
        if let Some(last) = ranges.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            ranges.push((start, end));
        }
    }

    let mut out = String::new();
    for (start, end) in ranges {
        let (old_start, new_start) = coords[start];
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        for op in &ops[start..end] {
            match op {
                Op::Context(_) => {
                    old_count += 1;
                    new_count += 1;
                }
                Op::Delete(_) => old_count += 1,
                Op::Add(_) => new_count += 1,
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));
        for op in &ops[start..end] {
            out.push('\n');
            match op {
                Op::Context(line) => {
                    out.push(' ');
                    out.push_str(line);
                }
                Op::Delete(line) => {
                    out.push('-');
                    out.push_str(line);
                }
                Op::Add(line) => {
                    out.push('+');
                    out.push_str(line);
                }
            }
        }
    }
    out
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
    fn task_versions_survive_partial_updates_without_changing_historical_diffs() {
        let input = json!({"name":"edit","input":{"path":"a.ts"},"output":[
            {"type":"diff","path":"a.ts","oldText":"one","newText":"two"},
            {"type":"diff","path":"a.ts","oldText":"two","newText":"three"}
        ]});
        assert!(task_file_changes(&input).is_empty());
        let mut done = json!({"complete":true});
        normalize_tool(&mut done, &input);
        let versions = task_file_changes(&done);
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0]["oldText"], "one");
        assert_eq!(versions[1]["newText"], "three");
        assert_eq!(done["file_changes"][0]["lines"][2]["text"], "+two");
        done["is_error"] = json!(true);
        assert!(task_file_changes(&done).is_empty());
    }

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

        let mut unnamed_terminal = json!({"name":"","input":{"command":"rein context --json"},"complete":false});
        normalize_tool(&mut unnamed_terminal, &json!({}));
        assert_eq!(unnamed_terminal["name"], "");
        let mut null_name = json!({"name":null,"input":{"command":"rein context --json"},"complete":true});
        normalize_tool(&mut null_name, &json!({}));
        assert_eq!(null_name["name"], "");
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

    #[test]
    fn normalizes_standard_acp_diff_content_blocks() {
        let edit = json!({
            "name": "File hello.txt",
            "complete": true,
            "is_error": false,
            "output": [{
                "type": "diff",
                "path": "/repo/hello.txt",
                "oldText": "line1\nline2\nline3\n",
                "newText": "line1\nline2_edited\nline3\n"
            }]
        });
        let changes = file_changes(&edit);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["path"], "/repo/hello.txt");
        assert_eq!(changes[0]["kind"], "modify");
        assert_eq!(changes[0]["format"], "unified");
        let lines = changes[0]["lines"].as_array().unwrap();
        assert_eq!(lines[0]["kind"], "hunk");
        assert!(lines.iter().any(|l| l["kind"] == "delete" && l["old"] == 2 && l["text"] == "-line2"));
        assert!(lines.iter().any(|l| l["kind"] == "add" && l["next"] == 2 && l["text"] == "+line2_edited"));

        let added = json!({
            "name": "write_file",
            "complete": true,
            "is_error": false,
            "output": [{
                "type": "diff",
                "path": "/repo/new.txt",
                "oldText": null,
                "newText": "alpha\nbeta\n"
            }]
        });
        let added_changes = file_changes(&added);
        assert_eq!(added_changes.len(), 1);
        assert_eq!(added_changes[0]["kind"], "add");
        assert_eq!(added_changes[0]["format"], "add");
        assert_eq!(added_changes[0]["lines"][0]["next"], 1);
        assert_eq!(added_changes[0]["lines"][1]["next"], 2);
    }
}
