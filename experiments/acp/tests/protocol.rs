use serde_json::Value;
use std::process::Command;

#[test]
fn streams_prompt_and_reconciles_model_options() {
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env("REIN_ACP_PROBE_CONFIG", "model=small")
        .env_remove("REIN_ACP_PROBE_CANCEL_MS")
        .args(["hello", env!("CARGO_BIN_EXE_fake-acp-agent")])
        .output()
        .expect("run probe");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let records: Vec<(&str, Value)> = stdout
        .lines()
        .map(|line| {
            let (kind, body) = line.split_once(' ').unwrap();
            (kind, serde_json::from_str(body).unwrap())
        })
        .collect();
    let config = records.iter().find(|(kind, _)| *kind == "config").unwrap();
    let thought = &config.1["configOptions"][1];
    assert_eq!(thought["category"], "thought_level");
    assert_eq!(thought["currentValue"], "low");
    assert_eq!(thought["options"].as_array().unwrap().len(), 1);
    let chunks: Vec<_> = records
        .iter()
        .filter(|(kind, _)| *kind == "update")
        .map(|(_, value)| value["update"]["content"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(chunks, ["fake ", "response"]);
    assert_eq!(records.last().unwrap().1["stopReason"], "end_turn");
}

#[test]
fn rejects_unavailable_thought_level() {
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env("REIN_ACP_PROBE_CONFIG", "model=small,thought=high")
        .env_remove("REIN_ACP_PROBE_CANCEL_MS")
        .args(["hello", env!("CARGO_BIN_EXE_fake-acp-agent")])
        .output()
        .expect("run probe");
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("prompt "));
}

#[test]
fn cancels_pending_turn_and_handles_permission() {
    let fake = env!("CARGO_BIN_EXE_fake-acp-agent");
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env("REIN_ACP_PROBE_CANCEL_MS", "100")
        .env("REIN_ACP_PROBE_TIMEOUT_MS", "5000")
        .args(["cancel", fake])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(r#""stopReason":"cancelled""#));
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env_remove("REIN_ACP_PROBE_CANCEL_MS")
        .args(["permission", fake])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains(r#""rawOutput":"deny""#));
}

#[test]
fn load_replays_history_while_resume_does_not() {
    for method in ["load", "resume"] {
        let output = Command::new(env!("CARGO_BIN_EXE_probe"))
            .env("REIN_ACP_PROBE_RESTORE", format!("{method}:fake-session"))
            .args(["hello", env!("CARGO_BIN_EXE_fake-acp-agent")])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        if method == "load" {
            assert!(stdout.find("historical response").unwrap() < stdout.find("load {").unwrap());
        } else {
            assert!(!stdout.contains("historical response"));
        }
        assert!(stdout.contains(r#""stopReason":"end_turn""#));
    }
}

#[test]
fn reports_missing_restore_capabilities_and_unavailable_session() {
    for (id, no_restore) in [("fake-session", true), ("missing-session", false)] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_probe"));
        command.env("REIN_ACP_PROBE_RESTORE", format!("load:{id}"));
        if no_restore {
            command.env("REIN_FAKE_NO_RESTORE", "1");
        }
        let output = command
            .args(["hello", env!("CARGO_BIN_EXE_fake-acp-agent")])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("prompt "));
    }
}

#[test]
fn reports_crash_and_timeout() {
    for prompt in ["crash", "hang"] {
        let output = Command::new(env!("CARGO_BIN_EXE_probe"))
            .env("REIN_ACP_PROBE_TIMEOUT_MS", "700")
            .args([prompt, env!("CARGO_BIN_EXE_fake-acp-agent")])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{prompt}");
    }
}

#[test]
fn receives_config_update_and_process_environment() {
    for (prompt, expected) in [
        ("config-update", r#""sessionUpdate":"config_option_update""#),
        ("env", "rein-fixture-sentinel"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_probe"))
            .env("REIN_FAKE_SENTINEL", "rein-fixture-sentinel")
            .args([prompt, env!("CARGO_BIN_EXE_fake-acp-agent")])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(expected));
    }
}

#[cfg(unix)]
#[test]
fn timeout_terminates_spawned_descendant() {
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env("REIN_ACP_PROBE_TIMEOUT_MS", "1500")
        .args(["child", env!("CARGO_BIN_EXE_fake-acp-agent")])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let pid = stdout
        .lines()
        .find_map(|line| {
            let body = line.strip_prefix("update ")?;
            let value: Value = serde_json::from_str(body).ok()?;
            value["update"]["content"]["text"]
                .as_str()?
                .parse::<u32>()
                .ok()
        })
        .expect("child pid notification");
    let pid = pid.to_string();
    for _ in 0..30 {
        let status = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        if !status.status.success()
            || String::from_utf8_lossy(&status.stdout)
                .trim_start()
                .starts_with('Z')
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("ACP process group left running descendant {pid}");
}

#[test]
fn continues_with_second_prompt_on_same_process() {
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env("REIN_ACP_PROBE_FOLLOW_UP", "hello again")
        .args(["hello", env!("CARGO_BIN_EXE_fake-acp-agent")])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.matches("session {").count(), 1);
    assert!(stdout.contains(r#"follow_up {"stopReason":"end_turn"}"#));
}

#[cfg(unix)]
#[test]
fn malformed_stdio_is_not_reported_as_a_successful_prompt() {
    let output = Command::new(env!("CARGO_BIN_EXE_probe"))
        .env("REIN_ACP_PROBE_TIMEOUT_MS", "2000")
        .args(["hello", "sh", "-c", "printf 'not-json\\n'; exit 0"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}
