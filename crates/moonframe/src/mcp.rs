//! `moonframe mcp <server>`: the MCP servers this build serves over stdio,
//! for the agents it starts (offered with each session) and for any agent
//! told the command. Handled before anything else starts, as stdout is the
//! protocol's.
//!
//!   moonframe mcp diagrams [--dir FOLDER] [--agent NAME] [--run ID]
//!   moonframe mcp edit [--dir FOLDER] [--agent NAME]

#[cfg(any(feature = "diagram", feature = "tracks"))]
use std::path::PathBuf;
use std::process::ExitCode;

/// `Some` when the command line asks for an MCP server: its exit code.
pub(crate) fn run_if_asked() -> Option<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.strip_prefix(&["mcp".to_owned()])?;
    Some(run(rest))
}

fn run(words: &[String]) -> ExitCode {
    let mut words = words.iter();
    match words.next().map(String::as_str) {
        #[cfg(feature = "diagram")]
        Some("diagrams") => {
            let (mut dir, mut agent, mut run) = (None, None, None);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--dir" => dir = words.next().map(PathBuf::from),
                    "--agent" => agent = words.next().cloned(),
                    "--run" => run = words.next().cloned(),
                    other => {
                        eprintln!("moonframe mcp diagrams: unknown option `{other}`");
                        return ExitCode::from(2);
                    },
                }
            }
            match moonframe_diagrams::serve_stdio(dir, agent, run) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("moonframe mcp diagrams: {e}");
                    ExitCode::FAILURE
                },
            }
        },
        #[cfg(feature = "tracks")]
        Some("edit") => {
            let (mut dir, mut agent) = (None, None);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--dir" => dir = words.next().map(PathBuf::from),
                    "--agent" => agent = words.next().cloned(),
                    other => {
                        eprintln!("moonframe mcp edit: unknown option `{other}`");
                        return ExitCode::from(2);
                    },
                }
            }
            match moonframe_edits::serve_stdio(dir, agent) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("moonframe mcp edit: {e}");
                    ExitCode::FAILURE
                },
            }
        },
        other => {
            let has: Vec<&str> = [
                (cfg!(feature = "diagram"), "diagrams"),
                (cfg!(feature = "tracks"), "edit"),
            ]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
            eprintln!(
                "moonframe mcp: no server `{}` in this build{}",
                other.unwrap_or(""),
                if has.is_empty() {
                    String::new()
                } else {
                    format!("; it has {}", has.join(", "))
                }
            );
            ExitCode::from(2)
        },
    }
}

/// The MCP servers to offer each agent session, `acp`'s runs and `chat`'s
/// chats alike, as ACP's `mcpServers` lists a stdio server: this
/// executable serving `diagrams` into the folder the `diagrams` provider
/// reads, and `edit` through the folder the `edit` provider answers.
#[cfg(all(
    any(feature = "diagram", feature = "tracks"),
    any(feature = "acp", feature = "chat")
))]
pub(crate) fn offer() {
    moonframe_providers::mcp::offer(|| {
        let Ok(exe) = std::env::current_exe() else {
            return Vec::new();
        };
        #[allow(unused_mut)]
        let mut servers = Vec::new();
        #[cfg(feature = "diagram")]
        servers.push(serde_json::json!({
            "name": "moonframe-diagrams",
            "command": exe,
            "args": ["mcp", "diagrams", "--dir", moonframe_diagrams::store::agents_dir(), "--agent", "{agent}", "--run", "{run}"],
            "env": [],
        }));
        #[cfg(feature = "tracks")]
        servers.push(serde_json::json!({
            "name": "moonframe-edit",
            "command": exe,
            "args": ["mcp", "edit", "--dir", moonframe_edits::mailbox::default_dir(), "--agent", "{agent}"],
            "env": [],
        }));
        servers
    });
}
