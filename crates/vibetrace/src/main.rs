//! `vibetrace` command line.

mod archive;
mod prices;
mod render;
mod watch;

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use notify_debouncer_full::notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, new_debouncer};
use tracing_subscriber::EnvFilter;
use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::omp::OmpAdapter;
use vibetrace_core::pricing::PriceTable;
use vibetrace_core::source::SourceError;

/// Which tool's sessions to read. Picked once in `main` as `&dyn
/// SourceAdapter`, so the rest of the CLI stays source-agnostic.
#[derive(ValueEnum, Clone, Copy, Debug)]
enum Source {
    Omp,
    ClaudeCode,
}

impl Source {
    /// `'static` means "this reference is valid for the whole program":
    /// `OmpAdapter` and `ClaudeCodeAdapter` are empty structs written as
    /// constants, so `&OmpAdapter` points to a value that never goes away
    /// and can be returned from this function without an owner to keep.
    fn adapter(self) -> &'static dyn SourceAdapter {
        match self {
            Source::Omp => &OmpAdapter,
            Source::ClaudeCode => &ClaudeCodeAdapter,
        }
    }

    /// The other value, suggested when `--source` doesn't match the file.
    fn other(self) -> &'static str {
        match self {
            Source::Omp => "claude-code",
            Source::ClaudeCode => "omp",
        }
    }
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the sessions found on this machine for the selected source.
    Sessions {
        /// Folder to scan (default: the source's own default location).
        #[arg(long)]
        root: Option<PathBuf>,
        /// Which tool's sessions to read.
        #[arg(long, value_enum, default_value_t = Source::Omp)]
        source: Source,
    },
    /// Show the agent tree of one session, with tokens, duration and cost.
    Inspect {
        /// Path to a session's main `.jsonl` file.
        session: PathBuf,
        /// LiteLLM price table (model_prices_and_context_window.json).
        /// Overrides the cached price table: given, it is used as is, no
        /// cache or network access. Omitted, the cached table is used (or
        /// refreshed automatically if missing or stale).
        #[arg(long)]
        prices: Option<PathBuf>,
        /// Print the parsed session as JSON instead of a tree.
        #[arg(long)]
        json: bool,
        /// Which tool wrote this session.
        #[arg(long, value_enum, default_value_t = Source::Omp)]
        source: Source,
    },
    /// Manage the local LiteLLM price table cache.
    Prices {
        #[command(subcommand)]
        command: PricesCommand,
    },
    /// Start the local web UI (milestone 2, not implemented yet).
    Serve {
        #[arg(long, default_value_t = 4317)]
        port: u16,
    },
    /// Copy every session found on disk into the local Archive, so it
    /// survives the Source's own cleanup. Unlike `sessions`/`inspect`,
    /// `--source` omitted means both Sources (indexing is about the whole
    /// history), oh-my-pi then Claude Code.
    Index {
        /// Restrict indexing to one Source (default: both).
        #[arg(long, value_enum)]
        source: Option<Source>,
        /// Archive file (default: `<data dir>/vibetrace/vibetrace.db`).
        #[arg(long)]
        db: Option<PathBuf>,
        /// Keep indexing after the full index: watch every selected
        /// Source's session directory and re-index it after each quiet
        /// second of file-system activity, printing each Session change
        /// (`<source> <id>: new|updated`) until Ctrl-C.
        #[arg(long)]
        watch: bool,
    },
}

#[derive(Subcommand)]
enum PricesCommand {
    /// Download a fresh price table now, whatever the cached file's age,
    /// and report the model count and cache path.
    Update,
}

fn main() -> Result<()> {
    // Logs go to stderr. Use e.g. `RUST_LOG=debug vibetrace ...` to see more.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::Sessions { root, source } => {
            let adapter = source.adapter();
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
            source,
        } => {
            let adapter = source.adapter();
            let session = adapter.load_session(&session).map_err(|err| match err {
                SourceError::NotASession(path) => anyhow::anyhow!(
                    "{} is not a session for --source {}; try --source {}",
                    path.display(),
                    adapter.name(),
                    source.other()
                ),
                other => anyhow::Error::from(other),
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&session)?);
            } else {
                let prices = match prices {
                    Some(path) => Some(load_prices(&path)?),
                    None => prices::load_or_refresh(),
                };
                print!("{}", render::tree(&session, prices.as_ref()));
            }
        }
        Command::Prices { command } => match command {
            PricesCommand::Update => {
                let (table, path) = prices::update()?;
                println!("{} model(s) written to {}", table.len(), path.display());
            }
        },
        Command::Serve { port } => {
            bail!("`serve` (port {port}) comes with milestone 2, see docs/roadmap.md");
        }
        Command::Index { source, db, watch } => {
            let db_path = match db {
                Some(path) => path,
                None => {
                    let data_dir = dirs::data_dir()
                        .context("no standard data directory on this system; pass --db <path>")?;
                    data_dir.join("vibetrace").join("vibetrace.db")
                }
            };
            if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
            let mut conn = archive::open(&db_path)?;

            let sources = match source {
                Some(source) => vec![source],
                None => vec![Source::Omp, Source::ClaudeCode],
            };
            let home = dirs::home_dir().context("cannot find the home directory")?;

            // With `--watch`, start watching every selected Source's root
            // that exists *before* the full index below, so writes made
            // during the full index are queued and handled as the loop's
            // first batch. `debouncer` must stay alive for the whole loop
            // (dropping it stops watching), so it travels along in
            // `watch_state` until `watch::run` below.
            let watch_state = if watch {
                let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
                let mut debouncer = new_debouncer(
                    Duration::from_secs(1),
                    None,
                    move |result: DebounceEventResult| match result {
                        Ok(events) => {
                            // Access events (a file opened or closed
                            // without writing, reported by inotify on
                            // Linux) are skipped: re-indexing reads the
                            // roots, which would trigger a new batch every
                            // second forever.
                            let paths: Vec<PathBuf> = events
                                .iter()
                                .filter(|event| !event.kind.is_access())
                                .flat_map(|event| event.paths.iter().cloned())
                                .collect();
                            if !paths.is_empty() {
                                let _ = tx.send(paths);
                            }
                        }
                        Err(errors) => {
                            for error in errors {
                                eprintln!("warning: file-system watcher error: {error}");
                            }
                        }
                    },
                )
                .context("starting the file-system watcher")?;

                let mut watched = Vec::new();
                for &source in &sources {
                    let adapter = source.adapter();
                    let root = adapter.default_root(&home);
                    if !root.exists() {
                        continue;
                    }
                    let canonical_root = fs::canonicalize(&root)
                        .with_context(|| format!("cannot watch {}", root.display()))?;
                    debouncer
                        .watch(&root, RecursiveMode::Recursive)
                        .with_context(|| format!("cannot watch {}", root.display()))?;
                    watched.push(watch::WatchedSource {
                        adapter,
                        root,
                        canonical_root,
                    });
                }
                if watched.is_empty() {
                    bail!("no selected Source has a session directory to watch");
                }
                Some((rx, debouncer, watched))
            } else {
                None
            };

            for source in sources {
                let adapter = source.adapter();
                let root = adapter.default_root(&home);
                let counts = if root.exists() {
                    let (counts, _changes) = archive::index_source(&mut conn, adapter, &root)
                        .with_context(|| {
                            format!("indexing {} from {}", adapter.name(), root.display())
                        })?;
                    counts
                } else {
                    eprintln!(
                        "warning: {} has no session directory at {}",
                        adapter.name(),
                        root.display()
                    );
                    archive::IndexCounts::default()
                };
                println!(
                    "{}: {} new, {} updated, {} unchanged, {} skipped",
                    adapter.name(),
                    counts.new,
                    counts.updated,
                    counts.unchanged,
                    counts.skipped
                );
            }
            println!("archive: {}", db_path.display());

            if let Some((rx, _debouncer, watched)) = watch_state {
                let watching = watched
                    .iter()
                    .map(|w| format!("{} ({})", w.adapter.name(), w.root.display()))
                    .collect::<Vec<_>>()
                    .join(", ");
                eprintln!("watching {watching}; press Ctrl-C to stop");
                watch::run(&mut conn, &watched, rx)?;
            }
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
