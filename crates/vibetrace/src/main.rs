//! `vibetrace` command line.

mod api;
mod archive;
mod front;
mod git;
#[cfg(test)]
mod opencode_store;
mod prices;
mod project;
mod render;
mod repository;
mod security;
mod template;
mod terminal;
mod token;
mod watch;
mod workflows;
mod writer;

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use tokio::sync::{broadcast, oneshot, watch as watch_channel};
use tracing_subscriber::EnvFilter;
use vibetrace_core::SourceAdapter;
use vibetrace_core::claude_code::ClaudeCodeAdapter;
use vibetrace_core::omp::OmpAdapter;
use vibetrace_core::opencode::OpenCodeAdapter;
use vibetrace_core::pricing::{PriceHistory, PriceTable};
use vibetrace_core::source::{SourceError, UserDirs};

/// Which tool's sessions vibetrace can also run: `sessions` and `inspect`
/// (frozen, issue #247), the Terminals and the Workflow steps. OpenCode is
/// not one of them (milestone 9b and 9c): see [`IndexedSource`].
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Omp,
    ClaudeCode,
}

impl Source {
    /// `'static` means "this reference is valid for the whole program":
    /// `OmpAdapter` and `ClaudeCodeAdapter` are empty structs written as
    /// constants, so `&OmpAdapter` points to a value that never goes away
    /// and can be returned from this function without an owner to keep.
    fn adapter(self) -> &'static (dyn SourceAdapter + Sync) {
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

/// Which tool's sessions `index` and `serve` read into the Archive: every
/// [`Source`], and OpenCode, which vibetrace only observes for now (ADR
/// 0024: the frozen `sessions` and `inspect` refuse it, a Terminal cannot
/// run it).
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum IndexedSource {
    Omp,
    ClaudeCode,
    #[value(name = "opencode")]
    OpenCode,
}

impl IndexedSource {
    /// The adapter of a runnable Source is its [`Source::adapter`]: each
    /// Source is mapped to its adapter once.
    fn adapter(self) -> &'static (dyn SourceAdapter + Sync) {
        match self.runnable() {
            Some(source) => source.adapter(),
            None => &OpenCodeAdapter,
        }
    }

    /// The [`Source`] a Terminal or a Workflow step can run, `None` for a
    /// Source that is only observed.
    fn runnable(self) -> Option<Source> {
        match self {
            IndexedSource::Omp => Some(Source::Omp),
            IndexedSource::ClaudeCode => Some(Source::ClaudeCode),
            IndexedSource::OpenCode => None,
        }
    }
}

/// The adapter of the Source named `name` ([`SourceAdapter::name`]), among
/// every Source the CLI indexes ([`IndexedSource`], OpenCode included),
/// whatever `--source` restricted indexing to: what the Archive and the API
/// resolve a stored or requested Source name with. `None` for a name this
/// build does not know.
fn adapter_named(name: &str) -> Option<&'static (dyn SourceAdapter + Sync)> {
    IndexedSource::value_variants()
        .iter()
        .map(|source| source.adapter())
        .find(|adapter| adapter.name() == name)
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
    /// Work with the workflow templates of a repository (`.vibetrace/workflows/`).
    Template {
        #[command(subcommand)]
        command: TemplateCommand,
    },
    /// Manage the access token every `/api` route requires (ADR 0004).
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Keep the Archive up to date (full index, then watch, like `index
    /// --watch`) while serving it on `127.0.0.1:<port>` until Ctrl-C: a
    /// local HTTP API (reads, plus declaring and hiding projects), an SSE
    /// stream of Session changes, and the web UI. Prints the link
    /// carrying the access token to open.
    Serve {
        /// Port to listen on (`127.0.0.1` only, never the network).
        #[arg(long, default_value_t = 4317)]
        port: u16,
        /// Restrict indexing and watching to one Source (default: all
        /// three). The API always serves the whole Archive regardless.
        #[arg(long, value_enum)]
        source: Option<IndexedSource>,
        /// Archive file (default: `<data dir>/vibetrace/vibetrace.db`).
        #[arg(long)]
        db: Option<PathBuf>,
        /// LiteLLM price table, as `inspect --prices` (default: the
        /// automatic download/cache; never fatal, just means estimated
        /// costs are unknown).
        #[arg(long)]
        prices: Option<PathBuf>,
        /// How many items of parallel steps may be active (running, or
        /// waiting for the user) at once, all Workflows together: the
        /// others wait for a place, first ready first served (at least 1).
        #[arg(
            long,
            default_value_t = workflows::DEFAULT_MAX_PARALLEL_ITEMS as u32,
            value_parser = clap::value_parser!(u32).range(1..)
        )]
        max_parallel_items: u32,
    },
    /// Copy every session found in a Source's Session store into the local
    /// Archive, so it survives the Source's own cleanup. Unlike
    /// `sessions`/`inspect`, `--source` omitted means all three Sources
    /// (indexing is about the whole history), oh-my-pi, Claude Code then
    /// OpenCode.
    Index {
        /// Restrict indexing to one Source (default: all three).
        #[arg(long, value_enum)]
        source: Option<IndexedSource>,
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
enum TokenCommand {
    /// Replace the access token with a fresh one. A running `serve` keeps
    /// the old token until it is restarted.
    Rotate,
}

#[derive(Subcommand)]
enum TemplateCommand {
    /// Validate templates and list every error with its line. Exits
    /// non-zero when a template has an error, when `<file>` does not exist
    /// or when no template is found.
    Check {
        /// Repository to check (default: the root of the working tree
        /// holding the current directory).
        #[arg(long)]
        project: Option<PathBuf>,
        /// Check this file only (default: every template of the
        /// repository).
        file: Option<PathBuf>,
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
                None => adapter.default_root(&user_dirs()?),
            };
            let sessions = adapter
                .discover(&root)
                .with_context(|| format!("cannot scan {}", root.display()))?;
            for session in &sessions {
                println!("{}", session.reference);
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
            // A file Source's reference is the path of its main file, so
            // the directory read from is never looked at.
            let root = session.parent().unwrap_or(Path::new(""));
            let session = adapter
                .read_session(root, &session.to_string_lossy())
                .and_then(|read| read.parse(adapter))
                .map_err(|err| match err {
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
                // `inspect` prices with the current table alone, valid at
                // every date: it never needs the Archive.
                let history = prices.map(PriceHistory::single).unwrap_or_default();
                print!("{}", render::tree(&session, &history));
            }
        }
        Command::Prices { command } => match command {
            PricesCommand::Update => {
                let (table, path) = prices::update()?;
                println!("{} model(s) written to {}", table.len(), path.display());
            }
        },
        Command::Template { command } => match command {
            TemplateCommand::Check { project, file } => {
                let cwd = std::env::current_dir().context("cannot find the current directory")?;
                let outcome = template::check(project, file, &cwd)?;
                print!("{}", outcome.output);
                if !outcome.all_valid {
                    std::process::exit(1);
                }
            }
        },
        Command::Token { command } => match command {
            TokenCommand::Rotate => {
                let path = token::default_path()?;
                token::rotate(&path)?;
                println!("new access token written to {}", path.display());
                println!("a running `vibetrace serve` keeps the old token until it is restarted");
            }
        },
        Command::Serve {
            port,
            source,
            db,
            prices,
            max_parallel_items,
        } => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .context("building the async runtime")?;
            runtime.block_on(run_serve(port, source, db, prices, max_parallel_items))?;
        }
        Command::Index { source, db, watch } => {
            let db_path = resolve_db_path(db)?;
            let conn = archive::open(&db_path)?;

            let sources = selected_sources(source);
            let dirs = user_dirs()?;
            let full_index = full_index_sources(&sources, &dirs);

            // With `--watch`, start watching every selected Source's root
            // that exists *before* the full index below, so writes made
            // during the full index are queued and handled as the writer
            // thread's first batch. `_watching` must stay alive for the
            // whole run (dropping it stops watching), so it stays bound
            // here until the writer thread is joined below. Watching holds
            // the only senders of the writer's request channel once
            // `request_tx` is dropped: without `--watch` there is none,
            // so the channel is handed over already closed and the writer
            // thread runs the full index, then ends.
            let (request_tx, request_rx) = mpsc::channel::<writer::WriterRequest>();
            let (watched, watching, _watching) = if watch {
                let (watching_guard, watched) =
                    watch::start_watching(&adapters(&sources), &dirs, request_tx.clone())?;
                let watching = watching_line(&watched);
                (watched, Some(watching), Some(watching_guard))
            } else {
                (Vec::new(), None, None)
            };
            drop(request_tx);

            let (events_tx, events_rx) = mpsc::channel();
            let handle = writer::spawn(conn, full_index, watched, request_rx, events_tx);

            // Session changes of the full index are never printed here
            // (they still count towards each Source's line below); once
            // it is done, `index --watch`'s own changes are.
            let mut full_index_done = false;
            for event in events_rx {
                match event {
                    writer::WriterEvent::SourceIndexed { source, counts } => {
                        println!("{}", count_line(source, &counts));
                    }
                    writer::WriterEvent::FullIndexDone => {
                        println!("archive: {}", db_path.display());
                        if let Some(watching) = &watching {
                            eprintln!("{watching}");
                        }
                        full_index_done = true;
                    }
                    writer::WriterEvent::SessionChange(change) => {
                        if full_index_done {
                            println!("{change}");
                        }
                    }
                }
            }

            handle
                .join()
                .map_err(|_| anyhow::anyhow!("writer thread panicked"))??;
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

/// The Archive file both `index` and `serve` write to: `--db <path>` if
/// given, else `<data dir>/vibetrace/vibetrace.db`, its parent directory
/// created if missing.
fn resolve_db_path(db: Option<PathBuf>) -> Result<PathBuf> {
    let db_path = match db {
        Some(path) => path,
        None => {
            let data_dir = dirs::data_dir()
                .context("no standard data directory on this system; pass --db <path>")?;
            data_dir.join("vibetrace").join("vibetrace.db")
        }
    };
    if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    Ok(db_path)
}

/// Takes the exclusive lock that makes one `serve` the only user of an
/// Archive: a non-blocking lock on `<db>.lock`, next to it. `serve` stops
/// the Workflows it finds in progress at startup, which are another
/// `serve`'s when that one is alive (issue #259), so it takes this lock
/// before anything is written. The lock lives as long as the returned
/// file and the OS releases it when the process ends, a crash included,
/// so a leftover `.lock` file never blocks.
fn lock_archive(db_path: &Path) -> Result<fs::File> {
    let lock_path = archive_lock_path(db_path);
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("creating {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            bail!("another serve is using the archive {}", db_path.display())
        }
        Err(fs::TryLockError::Error(err)) => {
            Err(err).with_context(|| format!("locking {}", lock_path.display()))
        }
    }
}

/// The lock file of an Archive: `<db>.lock`, next to it.
fn archive_lock_path(db_path: &Path) -> PathBuf {
    let mut name = db_path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// `--source` resolved to the Sources to index and watch: all three,
/// oh-my-pi, Claude Code then OpenCode, when omitted. Shared by `index`
/// and `serve`.
fn selected_sources(source: Option<IndexedSource>) -> Vec<IndexedSource> {
    match source {
        Some(source) => vec![source],
        None => vec![
            IndexedSource::Omp,
            IndexedSource::ClaudeCode,
            IndexedSource::OpenCode,
        ],
    }
}

/// Among the Sources indexed, those the Workflow engine can run (a step on
/// any other would find no session of its own in the Archive).
fn runnable_sources(indexed: &[IndexedSource]) -> Vec<Source> {
    indexed
        .iter()
        .filter_map(|source| source.runnable())
        .collect()
}

/// `sources`, each resolved to its adapter and default root from the
/// user's directories: the writer thread's full-index list. Shared by
/// `index` and `serve`.
fn full_index_sources(sources: &[IndexedSource], dirs: &UserDirs) -> Vec<writer::FullIndexSource> {
    sources
        .iter()
        .map(|&source| writer::FullIndexSource {
            adapter: source.adapter(),
            root: source.adapter().default_root(dirs),
        })
        .collect()
}

/// The user's directories, read from the environment, that the Sources'
/// default Session stores are found from.
fn user_dirs() -> Result<UserDirs> {
    let home = dirs::home_dir().context("cannot find the home directory")?;
    Ok(user_dirs_from(home, std::env::var_os("XDG_DATA_HOME")))
}

/// `$XDG_DATA_HOME` set to an empty value counts as not set, as the XDG
/// specification says.
fn user_dirs_from(home: PathBuf, xdg_data_home: Option<std::ffi::OsString>) -> UserDirs {
    UserDirs {
        home,
        data_home: xdg_data_home
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from),
    }
}

/// `sources`, each resolved to its adapter: what
/// [`watch::start_watching`] watches. Shared by `index --watch` and
/// `serve`.
fn adapters(sources: &[IndexedSource]) -> Vec<&'static (dyn SourceAdapter + Sync)> {
    sources.iter().map(|&source| source.adapter()).collect()
}

/// One Source's line once its full index is done, printed on stdout by
/// `index` and `serve`.
fn count_line(source: &str, counts: &archive::IndexCounts) -> String {
    format!(
        "{source}: {} new, {} updated, {} unchanged, {} skipped",
        counts.new, counts.updated, counts.unchanged, counts.skipped
    )
}

/// The line printed on stderr once the full index is done and watching
/// takes over, naming every watched Source and its root. Shared by
/// `index --watch` and `serve`.
fn watching_line(watched: &[watch::WatchedSource]) -> String {
    let sources = watched
        .iter()
        .map(|w| format!("{} ({})", w.adapter.name(), w.root.display()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("watching {sources}; press Ctrl-C to stop")
}

/// The Price history `serve` prices with (ADR 0018). With `--prices`
/// (`from_cache` false) it is that file as one version valid at every
/// date, and nothing is recorded. Otherwise the table loaded from the cache,
/// if any, is first recorded in the Archive with `valid_from` = the cache
/// file's modification time, that is when the table was downloaded (now when
/// the file's time cannot be read), then the history is whatever the Archive
/// holds: offline with no cached table it is still the one an earlier run
/// recorded. A failure to record or to read is only warned about: pricing
/// needs the history, serving does not.
///
/// It runs on `serve`'s own write connection before the writer thread
/// starts, so the history is complete before the first request and the
/// writer's full index never delays it.
fn serve_price_history(
    conn: &mut rusqlite::Connection,
    table: Option<PriceTable>,
    from_cache: bool,
) -> PriceHistory {
    if !from_cache {
        return table.map(PriceHistory::single).unwrap_or_default();
    }
    if let Some(table) = &table {
        let valid_from = prices::cache_path()
            .and_then(|path| prices::cache_mtime(&path))
            .map(chrono::DateTime::<chrono::Utc>::from)
            .unwrap_or_else(chrono::Utc::now);
        if let Err(err) = archive::record_model_prices(conn, table, valid_from) {
            eprintln!("warning: cannot record the price table: {err:#}");
        }
    }
    archive::load_price_history(conn).unwrap_or_else(|err| {
        eprintln!("warning: cannot read the price history: {err:#}");
        PriceHistory::default()
    })
}

/// `serve`'s startup and run loop (spec #39 / ticket #44), in the order
/// the spec fixes: open the Archive's write connection (creating it on
/// first use); load the price table (never fatal); start watching the
/// selected Sources exactly as `index --watch` does, *before* the full
/// index; bind the listener (a taken port is an error naming the
/// address); print `archive: <path>` and the listening URL; spawn the
/// writer thread; serve HTTP until Ctrl-C.
///
/// A forwarding thread turns writer events into the same output as
/// `index --watch` (count lines, then the `watching ...` line) and
/// publishes every `SessionChange` — full index included — to a
/// `tokio::sync::broadcast` channel `GET /api/events` subscribes to.
/// Ctrl-C and a writer error both flip the same
/// `tokio::sync::watch::Sender<bool>`: axum's graceful shutdown awaits
/// it, and so does every open SSE stream (`crate::api::events`), so
/// shutdown never waits on a connected browser tab. The writer thread
/// itself is never joined by the async side (only the forwarding thread
/// joins it, to learn whether it ended with an error): the process
/// exits once `axum::serve` returns, and SQLite rolls back whatever
/// transaction was in flight (WAL).
async fn run_serve(
    port: u16,
    source: Option<IndexedSource>,
    db: Option<PathBuf>,
    prices_path: Option<PathBuf>,
    max_parallel_items: u32,
) -> Result<()> {
    let db_path = resolve_db_path(db)?;
    // Held until the process ends: no other `serve` may use this Archive.
    let _archive_lock = lock_archive(&db_path)?;
    let worktree_root = dirs::data_dir()
        .context("no standard data directory on this system")?
        .join("vibetrace")
        .join("worktrees");
    let mut conn = archive::open(&db_path)?;

    let from_cache = prices_path.is_none();
    let prices = match prices_path {
        Some(path) => Some(load_prices(&path)?),
        None => prices::load_or_refresh(),
    };
    let price_history = serve_price_history(&mut conn, prices, from_cache);

    let sources = selected_sources(source);
    let dirs = user_dirs()?;
    let full_index = full_index_sources(&sources, &dirs);

    // Watching starts before the full index below, like `index --watch`
    // (see its own comment): `_watching` stays bound here for the whole
    // run, dropped only when this function returns.
    let (request_tx, request_rx) = mpsc::channel::<writer::WriterRequest>();
    let (_watching, watched) =
        watch::start_watching(&adapters(&sources), &dirs, request_tx.clone())?;
    let watching = watching_line(&watched);

    let token = token::load_or_create(&token::default_path()?)?;

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("cannot listen on {addr}"))?;
    let addr = listener
        .local_addr()
        .context("reading the listening address")?;
    println!("archive: {}", db_path.display());
    println!("listening on http://{addr}/?token={token}");

    let (events_tx, events_rx) = mpsc::channel();
    let handle = writer::spawn(conn, full_index, watched, request_rx, events_tx);

    let (changes_tx, _) = broadcast::channel(256);
    let (shutdown_tx, shutdown_rx) = watch_channel::channel(false);

    // The forwarding thread below sends the writer's final `Result<()>`
    // here once its event loop ends (the batch channel closed): `serve`
    // checks it, non-blocking, once `axum::serve` returns, so a writer
    // error is printed (the default `main`'s `Result<()>` error print)
    // and exits non-zero, exactly like `index`.
    let (writer_result_tx, mut writer_result_rx) = oneshot::channel::<Result<()>>();
    {
        let changes_tx = changes_tx.clone();
        let shutdown_tx = shutdown_tx.clone();
        thread::spawn(move || {
            for event in events_rx {
                match event {
                    writer::WriterEvent::SourceIndexed { source, counts } => {
                        println!("{}", count_line(source, &counts));
                    }
                    writer::WriterEvent::FullIndexDone => eprintln!("{watching}"),
                    writer::WriterEvent::SessionChange(change) => {
                        let _ = changes_tx.send(change);
                    }
                }
            }
            let result: Result<()> = match handle.join() {
                Ok(inner) => inner,
                Err(_) => Err(anyhow::anyhow!("writer thread panicked")),
            };
            let failed = result.is_err();
            let _ = writer_result_tx.send(result);
            if failed {
                let _ = shutdown_tx.send(true);
            }
        });
    }

    {
        let shutdown_tx = shutdown_tx.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            let _ = shutdown_tx.send(true);
        });
    }

    // The step Terminals' events (current session changed, Source exited,
    // Terminal closed) go to the Workflow engine, which runs the interactive
    // steps (spec #109).
    let (step_events_tx, step_events_rx) = std::sync::mpsc::channel();
    let terminals = terminal::Terminals::start(
        terminal::TerminalConfig::new(&dirs.home),
        request_tx.clone(),
        step_events_tx,
    );
    let state = api::AppState {
        db_path: Arc::new(db_path.clone()),
        prices: Arc::new(price_history),
        changes: changes_tx,
        shutdown: shutdown_rx,
        writer: request_tx.clone(),
        token: Arc::new(token),
        port: addr.port(),
        workflows: workflows::Workflows::start(
            workflows::WorkflowConfig {
                max_parallel_items: max_parallel_items as usize,
                ..workflows::WorkflowConfig::new(worktree_root)
            },
            db_path,
            request_tx,
            terminals.clone(),
            step_events_rx,
        ),
        terminals,
        sources: Arc::new(runnable_sources(&sources)),
    };
    api::serve(listener, state).await.context("serving HTTP")?;

    if let Ok(Err(err)) = writer_result_rx.try_recv() {
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_xdg_data_home_is_no_xdg_data_home() {
        let home = PathBuf::from("/Users/demo");

        assert_eq!(
            user_dirs_from(home.clone(), Some("/data".into())).data_home,
            Some(PathBuf::from("/data"))
        );
        assert_eq!(user_dirs_from(home.clone(), None).data_home, None);
        assert_eq!(user_dirs_from(home, Some("".into())).data_home, None);
    }

    #[test]
    fn one_serve_per_archive() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("vibetrace.db");
        let other = dir.path().join("other.db");

        let first = lock_archive(&db).expect("a first lock succeeds");

        let err = lock_archive(&db).expect_err("a second lock on the same Archive fails");
        assert!(
            err.to_string().contains(&db.display().to_string()),
            "the message names the Archive: {err}"
        );
        assert!(
            err.to_string().contains("another serve"),
            "the message says why: {err}"
        );

        let _other = lock_archive(&other).expect("another Archive is not locked");

        drop(first);
        lock_archive(&db).expect("the lock is free once the first is dropped");
    }
}
