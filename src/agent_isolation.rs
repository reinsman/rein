//! Process restrictions for Rein's control plane when a system Agent is configured.
use anyhow::{Context, Result};
use std::{net::SocketAddr, path::PathBuf};

#[cfg(target_os = "macos")]
const SANDBOX: &str = "/usr/bin/sandbox-exec";

pub(crate) fn available() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        anyhow::ensure!(
            std::process::Command::new(SANDBOX)
                .args(["-p", "(version 1) (allow default)", "/usr/bin/true"])
                .status()
                .context("start macOS Agent isolation")?
                .success(),
            "macOS Agent isolation could not be initialized"
        );
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    anyhow::bail!("system Agent requires a supported process isolation backend (currently macOS)")
}

pub(crate) fn restrict(
    directory: &std::path::Path,
    console: SocketAddr,
    artifacts: &[PathBuf],
    options: &mut a2alinker::Options,
) -> Result<()> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (directory, console, artifacts, options);
        available()
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write as _;
        use std::{
            fmt::Write,
            fs,
            os::unix::fs::{OpenOptionsExt, PermissionsExt},
        };

        const WRAPPER: &str = r#"#!/bin/bash
exec /usr/bin/sandbox-exec -p "$REIN_SANDBOX_PROFILE" /bin/bash --noprofile --norc -c '
  agent_exe=$REIN_NATIVE_EXECUTABLE
  prepare=$REIN_NATIVE_PREPARE
  unset REIN_SANDBOX_PROFILE REIN_NATIVE_EXECUTABLE REIN_NATIVE_PREPARE
  agent_args=("$@")
  if [ -n "$prepare" ]; then
    eval "$prepare" </dev/null >&2 || exit $?
  fi
  exec "$agent_exe" "${agent_args[@]}"
' rein-isolated-agent "$@"
"#;
        fn path(value: &std::path::Path) -> Result<String> {
            let value = value
                .to_str()
                .context("Agent isolation paths must be UTF-8")?;
            anyhow::ensure!(
                !value.chars().any(char::is_control),
                "Agent isolation paths cannot contain control characters"
            );
            Ok(serde_json::to_string(value)?)
        }

        let root = directory.canonicalize()?;
        let wrapper = root.join("isolated-agent.sh");
        if fs::read_to_string(&wrapper).as_deref().ok() != Some(WRAPPER) {
            let temp = root.join(format!(".isolated-agent-{}", uuid::Uuid::new_v4()));
            let result = (|| -> Result<()> {
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o700)
                    .open(&temp)?;
                file.write_all(WRAPPER.as_bytes())?;
                fs::rename(&temp, &wrapper)?;
                Ok(())
            })();
            if result.is_err() {
                let _ = fs::remove_file(&temp);
            }
            result?;
        }
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))?;

        let mut profile = format!(
            "(version 1)\n(allow default)\n(deny network-outbound (remote ip \"*:{}\"))\n(deny network-outbound (remote unix-socket (path {})))\n(deny signal (require-not (target self)))\n(deny mach-priv-task-port)\n(deny process-info-pidinfo (require-not (target self)))\n(deny appleevent-send)\n(deny mach-lookup (global-name \"com.apple.coreservices.launchservicesd\") (global-name \"com.apple.coreservices.launchservicesd.xpc\"))\n",
            console.port(),
            path(&root.join("reind.sock"))?,
        );
        let root_rule = path(&root)?;
        write!(
            profile,
            "(deny file-write* (require-all (subpath {root_rule})"
        )?;
        for artifact in artifacts {
            let parent = artifact
                .parent()
                .context("artifact path has no parent")?
                .canonicalize()?;
            let candidate = parent.join(artifact.file_name().context("artifact has no name")?);
            anyhow::ensure!(
                candidate.starts_with(&root),
                "artifact is outside the Rein state directory"
            );
            let filter = if candidate.is_dir() {
                "subpath"
            } else {
                "literal"
            };
            write!(profile, " (require-not ({filter} {}))", path(&candidate)?)?;
        }
        if let Some(native) = options.native_config_directory()?
            && let Ok(native) = native.canonicalize()
            && native.starts_with(root.join("agents"))
        {
            // Permit provider runtime data in the existing independent configuration directory.
            // Administrative settings in that directory remain protected by the root rule.
            for directory in [
                "sessions",
                "archived_sessions",
                "log",
                "tmp",
                "cache",
                "memories",
                "shell_snapshots",
                "todos",
            ] {
                write!(
                    profile,
                    " (require-not (subpath {}))",
                    path(&native.join(directory))?
                )?;
            }
            for file in [
                "session_index.jsonl",
                "history.jsonl",
                "state_5.sqlite",
                "state_5.sqlite-shm",
                "state_5.sqlite-wal",
                "logs_2.sqlite",
                "logs_2.sqlite-shm",
                "logs_2.sqlite-wal",
            ] {
                write!(
                    profile,
                    " (require-not (literal {}))",
                    path(&native.join(file))?
                )?;
            }
        }
        profile.push_str("))\n");
        for entry in [
            "reind.sqlite",
            "reind.sqlite-shm",
            "reind.sqlite-wal",
            "memory.json",
            "daemon.log",
        ] {
            writeln!(
                profile,
                "(deny file-read-data (literal {}))",
                path(&root.join(entry))?
            )?;
        }
        let daemon = std::env::current_exe()?.canonicalize()?;
        for executable in [daemon.clone(), daemon.with_file_name("rein")] {
            writeln!(
                profile,
                "(deny file-write* (literal {}))",
                path(&executable)?
            )?;
        }

        let executable = options.executable();
        options.agent.env.insert(
            "REIN_NATIVE_EXECUTABLE".into(),
            executable
                .to_str()
                .context("Agent executable must be UTF-8")?
                .into(),
        );
        options.agent.env.insert(
            "REIN_NATIVE_PREPARE".into(),
            options.agent.prepare.take().unwrap_or_default(),
        );
        options
            .agent
            .env
            .insert("REIN_SANDBOX_PROFILE".into(), profile);
        options.agent.executable = Some(wrapper);
        Ok(())
    }
}
