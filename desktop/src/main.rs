use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{env, net::SocketAddr, path::PathBuf, process::Command};
use tauri::{Url, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};

#[derive(Deserialize)]
struct Status {
    console_url: String,
}

fn console_url(value: &str) -> Result<Url> {
    let address: SocketAddr = value
        .strip_prefix("http://")
        .context("expected HTTP")?
        .parse()?;
    ensure!(
        address.ip().is_loopback() && address.port() != 0,
        "invalid Console address"
    );
    Ok(Url::parse(value)?)
}

fn connect() -> Result<Url> {
    let cli = env::current_exe()?.with_file_name("rein");
    let mut command = Command::new(cli);
    let home = PathBuf::from(env::var_os("HOME").context("missing HOME")?);
    if cfg!(debug_assertions) {
        if env::var_os("REIND_HOME").is_none() && env::var_os("REIN_HOME").is_none() {
            command.env("REIND_HOME", home.join(".rein-dev"));
        }
        if env::var_os("REIND_HTTP_ADDR").is_none() {
            command.env("REIND_HTTP_ADDR", "127.0.0.1:8921");
        }
    }
    // Finder does not load the user's interactive shell configuration.
    let mut paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect();
    for path in [
        home.join(".local/bin"),
        home.join(".cargo/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ] {
        if path.is_dir() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    let output = command
        .env("PATH", env::join_paths(paths)?)
        .args(["daemon", "start", "--json"])
        .output()
        .context("launch bundled rein CLI")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status: Status = serde_json::from_slice(&output.stdout)?;
    console_url(&status.console_url)
}

fn main() -> Result<()> {
    let url = connect()?;
    let origin = url.origin();
    tauri::Builder::default()
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            {
                use tauri::{Manager, ipc::CapabilityBuilder};
                app.add_capability(
                    CapabilityBuilder::new("console-titlebar")
                        .window("main")
                        .local(false)
                        .remote(url.to_string())
                        .permission("core:window:allow-start-dragging")
                        .permission("core:window:allow-internal-toggle-maximize"),
                )?;
            }
            let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title(if cfg!(debug_assertions) {
                    "Rein Dev"
                } else {
                    "Rein"
                })
                .inner_size(1320., 860.)
                .min_inner_size(900., 600.)
                .center();
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true)
                .traffic_light_position(tauri::LogicalPosition::new(14., 14.))
                .initialization_script("window.__REIN_MACOS__ = true;");
            builder
                .on_navigation(move |next| next.origin() == origin)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}

#[test]
fn only_accept_loopback_console_endpoints() {
    for address in ["http://127.0.0.1:8920", "http://[::1]:1234"] {
        assert!(console_url(address).is_ok());
    }
    for address in [
        "https://127.0.0.1:8920",
        "http://0.0.0.0:8920",
        "http://example.org:80",
        "http://127.0.0.1:0",
        "http://127.0.0.1:80/other",
    ] {
        assert!(console_url(address).is_err());
    }
}
