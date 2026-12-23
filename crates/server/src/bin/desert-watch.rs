//! Standalone CS2 demo auto-uploader CLI (`desert-watch`).
//!
//! Watches local CS2 `replays/` folders (auto-detected via Steam `libraryfolders.vdf` or
//! specified via `--dir`), waits for `.dem` files to finish writing, deduplicates via SHA-256
//! against local state and `GET /api/matches/exists/{sha256}`, and uploads new demos to
//! `POST /api/analyze` on a local or remote Desert server.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use cs2_server::http_client::{check_exists, upload_demo};
use cs2_server::sha256::sha256_file_hex;
use cs2_server::watcher::{
    detect_cs2_demo_dirs, home_dir, list_demo_files_newest_first, parse_watch_dir_list,
    StabilityTracker, DEFAULT_WATCH_INTERVAL_SECS,
};

const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:3000";

#[derive(Debug, Clone)]
struct CliArgs {
    server: String,
    dirs: Vec<PathBuf>,
    interval_secs: u64,
    backfill: Option<usize>,
    once: bool,
    state_path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UploadState {
    uploaded_sha256: BTreeSet<String>,
}

impl UploadState {
    fn load(path: &Path) -> Self {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    fn contains(&self, sha256: &str) -> bool {
        self.uploaded_sha256.contains(sha256)
    }

    fn record(&mut self, sha256: String, path: &Path) {
        if self.uploaded_sha256.insert(sha256) {
            if let Err(err) = self.save(path) {
                eprintln!("[warn] failed saving state file {}: {err}", path.display());
            }
        }
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        cs2_server::store::write_atomic(path, &json)
    }
}

fn default_state_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".desert")
        .join("uploaded.json")
}

fn print_help() {
    println!(
        "\
desert-watch {version} — Automatic CS2 Demo Uploader for Desert

USAGE:
    desert-watch [OPTIONS]

OPTIONS:
    --server <URL>       Desert server base URL [default: {DEFAULT_SERVER_URL}, env: DESERT_SERVER]
    --dir <PATH>         CS2 demo folder to watch (repeatable; env: DESERT_WATCH_DIR comma-separated;
                         defaults to auto-detected Steam/CS2 replays folders)
    --interval <SECS>    Poll interval in seconds [default: {DEFAULT_WATCH_INTERVAL_SECS}]
    --backfill <N>       Upload up to N most recent existing .dem files on startup
                         [default: 0 in watch mode; all existing in --once mode]
    --once               Scan once, upload eligible demos, and exit
    --state <PATH>       Local JSON state of uploaded SHA-256 digests [default: ~/.desert/uploaded.json]
    -h, --help           Print help information
    -V, --version        Print version information

EXAMPLES:
    desert-watch
    desert-watch --server http://192.168.1.50:3000 --backfill 3
    desert-watch --dir \"/path/to/csgo/replays\" --once
",
        version = env!("CARGO_PKG_VERSION")
    );
}

enum ParseOutcome {
    Run(CliArgs),
    ExitOk,
}

fn parse_args<I: IntoIterator<Item = String>>(iter: I) -> Result<ParseOutcome, String> {
    let mut server = std::env::var("DESERT_SERVER")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER_URL.to_string());

    let mut dirs = std::env::var("DESERT_WATCH_DIR")
        .ok()
        .map(|v| parse_watch_dir_list(&v))
        .unwrap_or_default();

    let mut interval_secs = DEFAULT_WATCH_INTERVAL_SECS;
    let mut backfill: Option<usize> = None;
    let mut once = false;
    let mut state_path = default_state_path();

    let mut args = iter.into_iter();
    let _bin = args.next();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(ParseOutcome::ExitOk);
            }
            "-V" | "--version" => {
                println!("desert-watch {}", env!("CARGO_PKG_VERSION"));
                return Ok(ParseOutcome::ExitOk);
            }
            "--once" => {
                once = true;
            }
            "--server" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing value for --server".to_string())?;
                server = val;
            }
            "--dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing value for --dir".to_string())?;
                for parsed in parse_watch_dir_list(&val) {
                    if !dirs.contains(&parsed) {
                        dirs.push(parsed);
                    }
                }
            }
            "--interval" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing value for --interval".to_string())?;
                interval_secs = val
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid --interval value '{val}': expected positive integer"))?;
                if interval_secs == 0 {
                    return Err("--interval must be at least 1 second".to_string());
                }
            }
            "--backfill" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing value for --backfill".to_string())?;
                let n = val
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid --backfill value '{val}': expected integer >= 0"))?;
                backfill = Some(n);
            }
            "--state" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing value for --state".to_string())?;
                state_path = PathBuf::from(val);
            }
            other => {
                if let Some(val) = other.strip_prefix("--server=") {
                    server = val.to_string();
                } else if let Some(val) = other.strip_prefix("--dir=") {
                    for parsed in parse_watch_dir_list(val) {
                        if !dirs.contains(&parsed) {
                            dirs.push(parsed);
                        }
                    }
                } else if let Some(val) = other.strip_prefix("--interval=") {
                    interval_secs = val
                        .parse::<u64>()
                        .map_err(|_| format!("Invalid --interval value '{val}'"))?;
                    if interval_secs == 0 {
                        return Err("--interval must be at least 1 second".to_string());
                    }
                } else if let Some(val) = other.strip_prefix("--backfill=") {
                    backfill = Some(
                        val.parse::<usize>()
                            .map_err(|_| format!("Invalid --backfill value '{val}'"))?,
                    );
                } else if let Some(val) = other.strip_prefix("--state=") {
                    state_path = PathBuf::from(val);
                } else {
                    return Err(format!("Unknown argument '{other}'. Run with --help for usage."));
                }
            }
        }
    }

    Ok(ParseOutcome::Run(CliArgs {
        server: server.trim_end_matches('/').to_string(),
        dirs,
        interval_secs,
        backfill,
        once,
        state_path,
    }))
}

/// Process a single stable `.dem` file: hash -> check local state -> check server -> upload.
/// Returns `true` if the file was handled (uploaded, skipped, or permanently invalid) and
/// `false` if a transient failure occurred so the watcher can retry it later.
async fn process_demo_file(
    path: &Path,
    server_url: &str,
    state: &mut UploadState,
    state_path: &Path,
) -> bool {
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("demo.dem")
        .to_string();

    let path_for_hash = path.to_path_buf();
    let sha256 = match tokio::task::spawn_blocking(move || sha256_file_hex(&path_for_hash)).await {
        Ok(Ok(digest)) => digest,
        Ok(Err(err)) => {
            eprintln!("[warn] failed hashing {}: {err}", path.display());
            return false;
        }
        Err(err) => {
            eprintln!("[warn] hash task failed for {}: {err}", path.display());
            return false;
        }
    };

    if state.contains(&sha256) {
        println!("[skip] {filename} already recorded in local state");
        return true;
    }

    match check_exists(server_url, &sha256).await {
        Ok(resp) if resp.exists => {
            let id_label = resp.id.as_deref().unwrap_or("unknown");
            println!("[skip] {filename} already on server (id={id_label})");
            state.record(sha256, state_path);
            return true;
        }
        Ok(_) => {}
        Err(err) => {
            eprintln!("[error] failed checking server for {filename}: {err}");
            return false;
        }
    }

    let path_for_read = path.to_path_buf();
    let bytes = match tokio::task::spawn_blocking(move || fs::read(&path_for_read)).await {
        Ok(Ok(data)) => data,
        Ok(Err(err)) => {
            eprintln!("[warn] failed reading {}: {err}", path.display());
            return false;
        }
        Err(err) => {
            eprintln!("[warn] read task failed for {}: {err}", path.display());
            return false;
        }
    };

    let size_mib = bytes.len() as f64 / (1024.0 * 1024.0);
    println!("[upload] {filename} ({size_mib:.1} MiB) -> {server_url}/api/analyze");

    match upload_demo(server_url, &filename, &bytes).await {
        Ok(res) => {
            let id_label = res.match_id.as_deref().unwrap_or("n/a");
            let tag = if res.cached { "cached" } else { "done" };
            println!(
                "[{tag}] {filename} -> {} ({} {}-{} {}, {} rounds, id={id_label})",
                res.map_name,
                res.team_a_name,
                res.team_a_score,
                res.team_b_score,
                res.team_b_name,
                res.total_rounds
            );
            state.record(sha256, state_path);
            true
        }
        Err(err) => {
            eprintln!("[error] upload failed for {filename}: {err}");
            // Permanent client/parser errors (400/422) shouldn't endlessly retry the same corrupt file.
            err.starts_with("HTTP 400") || err.starts_with("HTTP 422")
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args(std::env::args()) {
        Ok(ParseOutcome::Run(args)) => args,
        Ok(ParseOutcome::ExitOk) => return ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = cs2_server::http_client::ParsedUrl::parse(&args.server) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }

    let watch_dirs = if args.dirs.is_empty() {
        detect_cs2_demo_dirs()
    } else {
        args.dirs.clone()
    };

    if watch_dirs.is_empty() {
        eprintln!(
            "error: no CS2 demo directories found automatically. Pass --dir <path/to/csgo/replays> or set DESERT_WATCH_DIR."
        );
        return ExitCode::FAILURE;
    }

    let mut state = UploadState::load(&args.state_path);

    println!("desert-watch {}", env!("CARGO_PKG_VERSION"));
    println!("  server:   {}", args.server);
    println!("  state:    {}", args.state_path.display());
    for dir in &watch_dirs {
        println!("  watching: {}", dir.display());
    }

    if args.once {
        let mut files = list_demo_files_newest_first(&watch_dirs);
        if let Some(limit) = args.backfill {
            files.truncate(limit);
        }
        files.reverse();
        if files.is_empty() {
            println!("[info] no .dem files found");
        } else {
            for (path, _) in files {
                let _ = process_demo_file(&path, &args.server, &mut state, &args.state_path).await;
            }
        }
        return ExitCode::SUCCESS;
    }

    let backfill_count = args.backfill.unwrap_or(0);
    let mut tracker = StabilityTracker::new();
    let backfill_files = tracker.seed_existing(&watch_dirs, backfill_count);

    if !backfill_files.is_empty() {
        println!(
            "[info] backfilling {} most recent existing demo(s)...",
            backfill_files.len()
        );
        for path in backfill_files {
            if !process_demo_file(&path, &args.server, &mut state, &args.state_path).await {
                tracker.unmark_processed(&path);
            }
        }
    }

    println!(
        "[ready] polling every {}s for newly finished CS2 demos (Ctrl+C to stop)",
        args.interval_secs
    );

    let mut ticker = tokio::time::interval(Duration::from_secs(args.interval_secs));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("\n[stop] shutting down desert-watch");
                break;
            }
            _ = ticker.tick() => {
                let ready = tracker.scan_dirs(&watch_dirs);
                for path in ready {
                    if !process_demo_file(&path, &args.server, &mut state, &args.state_path).await {
                        tracker.unmark_processed(&path);
                    }
                }
            }
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_repeated_dirs() {
        let parsed = parse_args([
            "desert-watch".to_string(),
            "--server".to_string(),
            "http://10.0.0.5:3000/".to_string(),
            "--dir".to_string(),
            "/tmp/replays1".to_string(),
            "--dir=/tmp/replays2".to_string(),
            "--interval".to_string(),
            "10".to_string(),
            "--backfill".to_string(),
            "3".to_string(),
            "--once".to_string(),
            "--state".to_string(),
            "/tmp/state.json".to_string(),
        ])
        .expect("parse args");

        let ParseOutcome::Run(cli) = parsed else {
            panic!("expected Run outcome");
        };
        assert_eq!(cli.server, "http://10.0.0.5:3000");
        assert_eq!(
            cli.dirs,
            vec![PathBuf::from("/tmp/replays1"), PathBuf::from("/tmp/replays2")]
        );
        assert_eq!(cli.interval_secs, 10);
        assert_eq!(cli.backfill, Some(3));
        assert!(cli.once);
        assert_eq!(cli.state_path, PathBuf::from("/tmp/state.json"));
    }

    #[tokio::test]
    async fn process_demo_file_skips_server_duplicate_and_persists_local_state() {
        let store = cs2_server::MatchStore::in_memory();
        let app =
            cs2_server::build_router_with_store(&cs2_server::ServerConfig::default(), store.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp_dir = std::env::temp_dir().join(format!(
            "desert_watch_cli_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let demo_path = tmp_dir.join("already_uploaded.dem");
        let demo_bytes = b"SYNTHETIC_DEMO_FOR_CLI_DEDUP";
        fs::write(&demo_path, demo_bytes).unwrap();
        let sha = cs2_server::sha256::sha256_hex(demo_bytes);

        let mut analysis = cs2_analytics::analyze_sample_match();
        analysis.match_info.is_sample = false;
        store.insert(&sha, &analysis, "auto").unwrap();

        let state_path = tmp_dir.join("uploaded.json");
        let mut state = UploadState::load(&state_path);
        assert!(!state.contains(&sha));

        let handled =
            process_demo_file(&demo_path, &format!("http://{addr}"), &mut state, &state_path).await;
        assert!(handled);
        assert!(state.contains(&sha));

        // Reloading state from disk preserves the recorded SHA-256.
        let reloaded = UploadState::load(&state_path);
        assert!(reloaded.contains(&sha));

        server.abort();
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
