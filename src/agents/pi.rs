use super::AgentConfig;
use crate::execution::native::NativeRunOptions;
use anyhow::Result;
use std::path::Path;

pub fn options(config: &AgentConfig) -> NativeRunOptions {
    NativeRunOptions {
        provider: a2alinker::AgentKind::Pi,
        workspace: config.directory.clone().unwrap_or_default(),
        executable: config.executable.clone(),
        native_config: config.native_config.clone(),
        model: config.model.clone(),
        prepare: config.prepare.clone(),
        ..Default::default()
    }
}

pub(crate) fn add_session_instructions(
    options: &mut a2alinker::Options,
    runtime: &Path,
    instructions: &str,
) -> Result<()> {
    if instructions.is_empty() {
        return Ok(());
    }
    let extension = runtime.join("pi-session-instructions.ts");
    let source = include_bytes!("pi-session-instructions.ts");
    if std::fs::read(&extension).ok().as_deref() != Some(source.as_slice()) {
        super::write_file(&extension, source, true)?;
    }
    options.agent.args.extend([
        "--extension".into(),
        extension.to_string_lossy().into_owned(),
    ]);
    options.agent.env.insert(
        "REIN_PI_SESSION_INSTRUCTIONS".into(),
        serde_json::to_string(instructions)?,
    );
    Ok(())
}
