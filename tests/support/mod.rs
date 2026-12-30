use std::{path::Path, process::Command, sync::OnceLock};

/// Cargo builds examples for a full test run, but skips them for --test NAME.
pub fn fake_agent() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let profile = Path::new(env!("CARGO_BIN_EXE_rein")).parent().unwrap();
        let executable = profile.join("examples/fake-acp-agent");
        if !executable.is_file() {
            let mut cargo = Command::new(env!("CARGO"));
            cargo.args(["build", "--locked", "--example", "fake-acp-agent"]);
            if profile.ends_with("release") {
                cargo.arg("--release");
            }
            assert!(cargo.status().expect("build test agent").success());
        }
        executable.to_str().unwrap().to_owned()
    })
}
