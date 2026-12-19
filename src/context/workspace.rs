use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub directory: String,
    pub git: bool,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub status: String,
    pub diff_stat: String,
    pub staged_diff_stat: String,
    pub files: Vec<String>,
}

fn bounded(text: String) -> String {
    const MAX: usize = 8_000;
    if text.len() <= MAX {
        return text;
    }
    let mut end = MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[truncated]", &text[..end])
}

async fn git(directory: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(directory)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .ok()?
        .ok()?;
    output
        .status
        .success()
        .then(|| bounded(String::from_utf8_lossy(&output.stdout).trim().to_owned()))
}

pub async fn capture(directory: &Path) -> WorkspaceSnapshot {
    let directory_display = directory.to_string_lossy().into_owned();
    let is_git = git(directory, &["rev-parse", "--is-inside-work-tree"])
        .await
        .as_deref()
        == Some("true");
    if is_git {
        let (head, branch, status, diff, staged) = tokio::join!(
            git(directory, &["rev-parse", "HEAD"]),
            git(directory, &["branch", "--show-current"]),
            git(directory, &["status", "--short"]),
            git(directory, &["diff", "--stat"]),
            git(directory, &["diff", "--cached", "--stat"]),
        );
        WorkspaceSnapshot {
            directory: directory_display,
            git: true,
            head,
            branch,
            status: status.unwrap_or_default(),
            diff_stat: diff.unwrap_or_default(),
            staged_diff_stat: staged.unwrap_or_default(),
            files: vec![],
        }
    } else {
        let mut files = Vec::new();
        if let Ok(entries) = std::fs::read_dir(directory) {
            for entry in entries.flatten().take(100) {
                files.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        files.sort();
        WorkspaceSnapshot {
            directory: directory_display,
            git: false,
            head: None,
            branch: None,
            status: String::new(),
            diff_stat: String::new(),
            staged_diff_stat: String::new(),
            files,
        }
    }
}
