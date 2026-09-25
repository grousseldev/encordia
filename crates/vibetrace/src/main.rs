//! `vibetrace` command line.

mod render;

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;
use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::pricing::PriceTable;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the Claude Code sessions found on this machine.
    Sessions {
        /// Folder to scan (default: ~/.claude/projects).
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Show the agent tree of one session, with tokens, duration and cost.
    Inspect {
        /// Path to a session file (`<sessionId>.jsonl`).
        session: PathBuf,
        /// LiteLLM price table (model_prices_and_context_window.json).
        /// Without it, costs are not shown.
        #[arg(long)]
        prices: Option<PathBuf>,
        /// Print the parsed session as JSON instead of a tree.
        #[arg(long)]
        json: bool,
    },
    /// Start the local web UI (milestone 2, not implemented yet).
    Serve {
        #[arg(long, default_value_t = 4317)]
        port: u16,
    },
}

fn main() -> Result<()> {
    // Logs go to stderr. Use e.g. `RUST_LOG=debug vibetrace ...` to see more.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let adapter = ClaudeCodeAdapter;

    match cli.command {
        Command::Sessions { root } => {
            let root = match root {
                Some(root) => root,
                None => {
                    let home = dirs::home_dir().context("cannot find the home directory")?;
                    adapter.default_root(&home)
                }
            };
            let sessions = adapter
                .discover(&root)
                .with_context(|| format!("cannot scan {}", root.display()))?;
            for path in &sessions {
                println!("{}", path.display());
            }
            eprintln!("{} session(s) in {}", sessions.len(), root.display());
        }
        Command::Inspect {
            session,
            prices,
            json,
        } => {
            let session = adapter
                .load_session(&session)
                .with_context(|| format!("cannot load {}", session.display()))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&session)?);
            } else {
                let prices = match prices {
                    Some(path) => Some(load_prices(&path)?),
                    None => None,
                };
                print!("{}", render::tree(&session, prices.as_ref()));
            }
        }
        Command::Serve { port } => {
            bail!("`serve` (port {port}) comes with milestone 2, see docs/architecture.md");
        }
    }
    Ok(())
}

fn load_prices(path: &PathBuf) -> Result<PriceTable> {
    let json =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let table = PriceTable::from_litellm_json(&json)
        .with_context(|| format!("{} is not a LiteLLM price table", path.display()))?;
    tracing::debug!(models = table.len(), "price table loaded");
    Ok(table)
}
