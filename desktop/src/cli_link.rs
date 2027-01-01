use serde::{Deserialize, Serialize};
use std::{fs, io, os::unix::fs::symlink, path::Path, process::Command, sync::Mutex};
use tauri::Manager;

const CLI: &str = "/Applications/Rein.app/Contents/MacOS/rein";
const LINK: &str = "/usr/local/bin/rein";
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Status,
    Install,
    Reinstall,
    Uninstall,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Installed,
    Missing,
    Conflict,
    Broken,
}

fn inspect(link: &Path) -> io::Result<Status> {
    match fs::read_link(link) {
        Ok(target) if target == Path::new(CLI) => Ok(Status::Installed),
        Ok(_) => Ok(Status::Conflict),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Status::Missing),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(Status::Conflict),
        Err(e) => Err(e),
    }
}

fn update(link: &Path, action: Action) -> io::Result<Status> {
    match (inspect(link)?, action) {
        (Status::Installed, Action::Uninstall | Action::Reinstall) => {
            fs::remove_file(link)?;
            if matches!(action, Action::Reinstall) {
                symlink(CLI, link)?;
            }
        }
        (Status::Missing, Action::Install | Action::Reinstall) => {
            fs::create_dir_all(link.parent().unwrap())?;
            symlink(CLI, link)?;
        }
        (status, _) => return Ok(status),
    }
    inspect(link)
}

// The webview can only select an operation. Never interpolate a user-supplied path or command.
fn authorized(action: Action) -> Result<Status, String> {
    let install =
        format!("/bin/mkdir -p /usr/local/bin && [ ! -d {LINK} ] && /bin/ln -sh {CLI} {LINK}");
    let remove =
        format!("[ -L {LINK} ] && [ \"$(/usr/bin/readlink {LINK})\" = {CLI} ] && /bin/rm {LINK}");
    let script = match (inspect(Path::new(LINK)).map_err(|e| e.to_string())?, action) {
        (Status::Missing, Action::Install | Action::Reinstall) => install,
        (Status::Installed, Action::Uninstall) => remove,
        (Status::Installed, Action::Reinstall) => format!("{remove} && {install}"),
        (status, _) => return Ok(status),
    };
    let output = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script (item 1 of argv) with administrator privileges",
            "-e",
            "end run",
            &script,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("未完成管理员授权或无法修改 /usr/local/bin/rein，请检查权限后重试。".into());
    }
    inspect(Path::new(LINK)).map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkInfo {
    status: Status,
    target: Option<std::path::PathBuf>,
    read_only: bool,
}

fn can_manage() -> io::Result<bool> {
    Ok(!cfg!(debug_assertions)
        && !tauri::is_dev()
        && std::env::current_exe()?.with_file_name("rein") == Path::new(CLI)
        && Path::new(CLI).is_file())
}

fn describe(link: &Path, read_only: bool) -> io::Result<LinkInfo> {
    let mut status = inspect(link)?;
    let target = if link.is_symlink() {
        let target = fs::read_link(link)?;
        if !link.try_exists()? {
            status = Status::Broken;
        }
        Some(target)
    } else {
        None
    };
    Ok(LinkInfo {
        status,
        target,
        read_only,
    })
}

fn manage(action: Action) -> Result<LinkInfo, String> {
    let _guard = LOCK.lock().map_err(|_| "无法访问命令行工具")?;
    let read_only = !can_manage().map_err(|e| e.to_string())?;
    if !matches!(action, Action::Status) {
        if read_only {
            return Err("当前仅可查看命令行工具状态".into());
        }
        match update(Path::new(LINK), action) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => authorized(action)?,
            result => result.map_err(|e| e.to_string())?,
        };
    }
    describe(Path::new(LINK), read_only).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cli_link(action: Action) -> Result<LinkInfo, String> {
    tauri::async_runtime::spawn_blocking(move || manage(action))
        .await
        .map_err(|e| e.to_string())?
}

pub fn first_launch(app: &tauri::App) -> anyhow::Result<()> {
    if !can_manage()? {
        return Ok(());
    }
    let dir = app.path().app_config_dir()?;
    fs::create_dir_all(&dir)?;
    // Record the attempt even if authorization is declined or the user later uninstalls.
    match fs::File::create_new(dir.join("cli-install-attempted")) {
        Ok(_) => {
            tauri::async_runtime::spawn_blocking(|| {
                if let Err(error) = manage(Action::Install) {
                    eprintln!("{error}");
                }
            });
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

#[test]
fn only_manage_our_link() {
    let dir = std::env::temp_dir().join(format!("rein-cli-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let link = dir.join("bin/rein");
    assert_eq!(update(&link, Action::Install).unwrap(), Status::Installed);
    assert_eq!(update(&link, Action::Reinstall).unwrap(), Status::Installed);
    assert_eq!(update(&link, Action::Uninstall).unwrap(), Status::Missing);
    symlink("other", &link).unwrap();
    let info = describe(&link, true).unwrap();
    assert_eq!(info.status, Status::Broken);
    assert_eq!(info.target.as_deref(), Some(Path::new("other")));
    fs::write(dir.join("bin/other"), "other").unwrap();
    assert_eq!(describe(&link, true).unwrap().status, Status::Conflict);
    for action in [Action::Install, Action::Reinstall, Action::Uninstall] {
        assert_eq!(update(&link, action).unwrap(), Status::Conflict);
    }
    fs::remove_file(&link).unwrap();
    fs::write(&link, "existing").unwrap();
    assert_eq!(update(&link, Action::Reinstall).unwrap(), Status::Conflict);
    assert_eq!(fs::read_to_string(&link).unwrap(), "existing");
    fs::remove_dir_all(dir).unwrap();
}
