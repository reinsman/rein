#[cfg(target_os = "macos")]
mod cli_link;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(target_os = "macos")]
mod shortcuts;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    env, fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
};
use tauri::{Url, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use tauri_plugin_window_state::{StateFlags, WindowExt};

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

fn connect(app: &tauri::App) -> Result<Url> {
    use tauri::Manager;
    // Only the development launcher can supply a live Vite origin.
    #[cfg(debug_assertions)]
    if tauri::is_dev()
        && let Ok(url) = env::var("REIN_DEV_URL")
    {
        return console_url(&url);
    }

    let cli = env::current_exe()?.with_file_name("rein");
    let home = PathBuf::from(env::var_os("HOME").context("missing HOME")?);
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
    let mut command = Command::new(cli);
    command.env("PATH", env::join_paths(paths)?);
    let version_dir = if cfg!(debug_assertions) || tauri::is_dev() {
        None
    } else {
        // Custom daemon homes (including DMG verification) must not mark the
        // user's default installation as upgraded.
        Some(
            match env::var_os("REIND_HOME").or_else(|| env::var_os("REIN_HOME")) {
                Some(dir) => PathBuf::from(dir),
                None => app.path().app_config_dir()?,
            },
        )
    };
    connect_daemon(
        &mut command,
        version_dir.as_deref(),
        env!("CARGO_PKG_VERSION"),
    )
}

fn connect_daemon(command: &mut Command, version_dir: Option<&Path>, version: &str) -> Result<Url> {
    let mut pending = None;
    if let Some(dir) = version_dir {
        let marker = dir.join("last-app-version");
        let changed = match fs::read_to_string(&marker) {
            Ok(previous) => previous.trim() != version,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => return Err(e).context("read last App version"),
        };
        if changed {
            fs::create_dir_all(dir)?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            writeln!(file, "{version}")?;
            pending = Some((file, marker));
        }
    }
    let action = if pending.is_some() {
        "restart"
    } else {
        "start"
    };
    let output = command
        .args(["daemon", action, "--json"])
        .output()
        .context("launch bundled rein CLI")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status: Status = serde_json::from_slice(&output.stdout)?;
    let url = console_url(&status.console_url)?;
    if let Some((file, marker)) = pending {
        file.persist(marker).context("save last App version")?;
    }
    Ok(url)
}

#[test]
fn restart_only_on_first_launch_or_version_change() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("last-app-version");
    let launch = |home: Option<&Path>, version: &str, expected: &str, reply: &str| {
        let mut command = Command::new("/bin/sh");
        command.env("EXPECTED", expected).env("REPLY", reply).args([
            "-c",
            r#"[ "$1" = daemon ] && [ "$2" = "$EXPECTED" ] && [ "$3" = --json ] && echo "$REPLY""#,
            "rein",
        ]);
        connect_daemon(&mut command, home, version)
    };
    let home = Some(dir.path());
    let ok = r#"{"console_url":"http://127.0.0.1:8920"}"#;
    launch(None, "dev", "start", ok).unwrap();
    assert!(!marker.exists());
    launch(home, "0.1.0-beta.1", "restart", ok).unwrap();
    launch(home, "0.1.0-beta.1", "start", ok).unwrap();
    assert!(launch(home, "0.1.0", "restart", "{}").is_err());
    assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "0.1.0-beta.1");
    launch(home, "0.1.0", "restart", ok).unwrap();
    launch(home, "0.1.0", "start", ok).unwrap();
}

#[cfg(target_os = "macos")]
fn open_project_directory() -> Result<Option<String>, &'static str> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel};

    let panel = NSOpenPanel::openPanel(MainThreadMarker::new().ok_or("Not on main thread")?);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(true);
    match panel.runModal() {
        response if response == NSModalResponseCancel => Ok(None),
        response if response == NSModalResponseOK => panel
            .URL()
            .and_then(|url| url.path())
            .map(|path| Some(path.to_string()))
            .ok_or("Missing directory path"),
        _ => Err("Directory picker failed"),
    }
}

#[cfg(target_os = "macos")]
#[tauri::command]
async fn pick_project_directory(app: tauri::AppHandle) -> Result<Option<String>, &'static str> {
    let (tx, mut rx) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.try_send(open_project_directory());
    })
    .map_err(|_| "Cannot open directory picker")?;
    rx.recv().await.ok_or("Directory picker unavailable")?
}

fn fit_to_screen(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    if window.is_maximized()? {
        return Ok(());
    }
    let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) else {
        return Ok(());
    };
    let area = monitor.work_area();
    let mut size = window.inner_size()?;
    if size.width > area.size.width || size.height > area.size.height {
        size.width = size.width.min(area.size.width);
        size.height = size.height.min(area.size.height);
        window.set_size(size)?;
    }
    let position = window.outer_position()?;
    let mut visible = position;
    visible.x = position.x.clamp(
        area.position.x,
        area.position.x + (area.size.width - size.width) as i32,
    );
    visible.y = position.y.clamp(
        area.position.y,
        area.position.y + (area.size.height - size.height) as i32,
    );
    if visible != position {
        window.set_position(visible)?;
    }
    Ok(())
}

fn activate_main(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(target_os = "macos")]
        let _ = app.show();
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn main() -> Result<()> {
    let flags = StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED;
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            activate_main(app);
        }))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(flags)
                .skip_initial_state("main")
                .build(),
        );
    #[cfg(target_os = "macos")]
    let app = app
        .menu(menu::localized)
        .manage(shortcuts::Bindings::default())
        .invoke_handler(tauri::generate_handler![
            pick_project_directory,
            shortcuts::sync_shortcuts,
            cli_link::cli_link
        ]);
    let mut context = tauri::generate_context!();
    // Only debug builds may use a separate namespace. All release channels share one.
    if cfg!(debug_assertions) {
        context.config_mut().identifier =
            if env::var("REIND_HTTP_ADDR").as_deref() == Ok("127.0.0.1:8921") {
                "com.reinsman.rein.dev.isolated"
            } else {
                "com.reinsman.rein.dev"
            }
            .into();
    }
    app.setup(move |app| {
            let url = connect(app)?;
            let origin = url.origin();
            #[cfg(target_os = "macos")]
            {
                use tauri::{Manager, ipc::CapabilityBuilder};
                app.add_capability(
                    CapabilityBuilder::new("console-main")
                        .window("main")
                        .local(false)
                        .remote(url.to_string())
                        .permission("allow-cli-link")
                        .permission("allow-sync-shortcuts")
                        .permission("allow-pick-project-directory")
                        .permission("core:window:allow-start-dragging")
                        .permission("core:window:allow-internal-toggle-maximize"),
                )?;
            }
            let (mut width, mut height) = (1520_f64, 980_f64);
            if let Some(screen) = app.primary_monitor()? {
                let area = screen.work_area().size.to_logical::<f64>(screen.scale_factor());
                width = width.min(area.width * 0.95);
                height = height.min(area.height * 0.95);
            }
            let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title(if cfg!(debug_assertions) {
                    "Rein Dev"
                } else {
                    "Rein"
                })
                .visible(false)
                .inner_size(width, height)
                .min_inner_size(900., 600.)
                .center();
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true)
                // Center the window controls at 21 pt in the 42 pt DesktopTitleBar.
                .traffic_light_position(tauri::LogicalPosition::new(14., 19.))
                .initialization_script(
                    "window.__REIN_MACOS__ = true;
                     window.__REIN_CLI_LINK__ = action => window.__TAURI_INTERNALS__.invoke('cli_link', { action });
                     window.__REIN_SYNC_SHORTCUTS__ = bindings => window.__TAURI_INTERNALS__.invoke('sync_shortcuts', { bindings });
                     window.__REIN_PICK_DIRECTORY__ = () => window.__TAURI_INTERNALS__.invoke('pick_project_directory');",
                );
            let window = builder
                .on_navigation(move |next| next.origin() == origin)
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            // Restore before showing so the default frame doesn't flash on relaunch.
            window.restore_state(flags)?;
            fit_to_screen(&window)?;
            #[cfg(target_os = "macos")]
            shortcuts::install(&window)?;
            window.show()?;
            #[cfg(target_os = "macos")]
            if let Err(error) = cli_link::first_launch(app) {
                eprintln!("CLI setup: {error}");
            }
            Ok(())
        })
        .build(context)?
        .run(|_app, _event| {
            // Finder and the Dock may reopen the existing process directly.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                activate_main(_app);
            }
        });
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
