//! Which external commands a wasm provider with the `exec` capability may run:
//! only the executable names or absolute paths listed in its `[exec] commands`
//! table, invoked directly with an argument array (never through a shell).
//!
//! ```toml
//! capabilities = ["exec"]
//!
//! [exec]
//! commands = ["signal-cli", "/usr/bin/osascript"]
//! env = ["SIGNAL_CLI_CONFIG"]   # optional host env vars to pass through
//! ```
//!
//! Running and supervising processes live in `exec.rs` (the `exec` feature).
//! This module is always built, so a manifest reads the same with or without
//! the feature.

use {serde::Deserialize, std::path::Path};

/// The capability's name, in provider.toml's `capabilities`.
pub const EXEC: &str = "exec";

/// Most commands a provider.toml may allow.
const MAX_COMMANDS: usize = 32;
/// Most host environment variables a provider.toml may pass through.
const MAX_ENV: usize = 64;

/// What a provider with `exec` and no commands is told.
pub(crate) const NEEDS_COMMANDS: &str = "`exec` needs `[exec]` with `commands`";

/// A provider's `[exec]` table, checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecAccess {
    /// Allowed executable names (found on PATH) or absolute paths.
    pub commands: Vec<String>,
    /// Extra host environment variables passed through to child processes.
    pub env: Vec<String>,
}

/// The table as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecFile {
    #[serde(default)]
    commands: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
}

impl ExecAccess {
    pub(crate) fn read(file: ExecFile) -> Result<Self, String> {
        if file.commands.len() > MAX_COMMANDS {
            return Err(format!(
                "`[exec] commands` names at most {MAX_COMMANDS} commands"
            ));
        }
        if file.env.len() > MAX_ENV {
            return Err(format!("`[exec] env` names at most {MAX_ENV} variables"));
        }
        let mut commands = Vec::with_capacity(file.commands.len());
        for command in file.commands {
            validate_command(&command)?;
            commands.push(command);
        }
        if commands.is_empty() {
            return Err(NEEDS_COMMANDS.to_owned());
        }
        let mut env = Vec::with_capacity(file.env.len());
        for name in file.env {
            if !valid_env_name(&name) {
                return Err(format!(
                    "`[exec] env`: `{name}` is not an environment variable name"
                ));
            }
            env.push(name);
        }
        Ok(Self { commands, env })
    }

    /// Whether `command` is explicitly listed in `[exec] commands`.
    pub fn allows_command(&self, command: &str) -> bool {
        self.commands.iter().any(|allowed| allowed == command)
    }
}

/// Checks one `[exec] commands` entry: either a plain executable name or an
/// absolute path without `..` components.
fn validate_command(command: &str) -> Result<(), String> {
    if command.is_empty() || command.contains('\0') {
        return Err("`[exec] commands`: empty or invalid command".to_owned());
    }
    let path = Path::new(command);
    if path.is_absolute() {
        if path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(format!(
                "`[exec] commands`: `{command}` may not contain `..`"
            ));
        }
        if path.file_name().is_none() {
            return Err(format!(
                "`[exec] commands`: `{command}` must name a program"
            ));
        }
        return Ok(());
    }
    if command == "."
        || command == ".."
        || command.contains(['/', '\\'])
        || command.chars().any(char::is_whitespace)
    {
        return Err(format!(
            "`[exec] commands`: `{command}` must be a program name or an absolute path"
        ));
    }
    Ok(())
}

/// Whether `name` is a valid environment variable name.
pub(crate) fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether `message` is one of `exec`'s answers: the app's own (no mod's name),
/// with a top-level `exec` key.
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) fn answer(message: &crate::Message) -> bool {
    message.from.is_empty()
        && matches!(&message.data, moonframe_core::Data::Map(fields) if fields.contains_key(EXEC))
}

/// Whether `message`, from a mod, looks like one of `exec`'s answers: a
/// provider with `exec` never sees such a message, so no mod can spoof a
/// child process.
#[cfg_attr(not(feature = "wasm"), allow(dead_code))]
pub(crate) fn forged(message: &crate::Message) -> bool {
    !message.from.is_empty()
        && matches!(&message.data, moonframe_core::Data::Map(fields) if fields.contains_key(EXEC))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use {crate::Manifest, std::fs};

    fn load(toml: &str) -> Result<Manifest, moonframe_core::Error> {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("provider.toml"), toml).unwrap();
        fs::write(dir.path().join("provider.wasm"), "").unwrap();
        Manifest::load("bridge", dir.path())
    }

    #[test]
    fn manifest_accepts_commands_and_env() {
        #[cfg(windows)]
        let abs = "C:\\Windows\\System32\\cmd.exe";
        #[cfg(not(windows))]
        let abs = "/usr/bin/osascript";
        let manifest = load(&format!(
            "kind = 'wasm'\ncapabilities = ['exec']\n\
             [exec]\ncommands = ['signal-cli', '{abs}']\n\
             env = ['SIGNAL_CLI_CONFIG']\n"
        ))
        .unwrap();
        let exec = manifest.exec.unwrap();
        assert_eq!(exec.commands, ["signal-cli", abs]);
        assert_eq!(exec.env, ["SIGNAL_CLI_CONFIG"]);
        assert!(exec.allows_command("signal-cli"));
        assert!(!exec.allows_command("sh"));
    }

    #[test]
    fn manifest_refuses_bad_exec_tables() {
        assert!(load("kind = 'wasm'\ncapabilities = ['exec']\n").is_err());
        assert!(load("kind = 'wasm'\n[exec]\ncommands = ['echo']\n").is_err());
        assert!(
            load("kind = 'wasm'\ncapabilities = ['exec']\n[exec]\ncommands = ['./sh']\n").is_err()
        );
        assert!(
            load("kind = 'wasm'\ncapabilities = ['exec']\n[exec]\ncommands = ['/usr/../bin/sh']\n")
                .is_err()
        );
        assert!(
            load("kind = 'wasm'\ncapabilities = ['exec']\n[exec]\ncommands = ['echo']\nenv = ['BAD=1']\n")
                .is_err()
        );
    }
}
