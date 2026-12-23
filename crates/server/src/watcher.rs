//! CS2 demo folder auto-detection, Steam `libraryfolders.vdf` parsing,
//! write-stability polling, and built-in background watcher for `cs2-server`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::handlers::sanitize_filename;
use crate::sha256::sha256_file_hex;
use crate::store::{MatchStore, MAX_STORED_MATCHES};

/// Default polling interval for demo directory watchers (seconds).
pub const DEFAULT_WATCH_INTERVAL_SECS: u64 = 5;

/// Number of consecutive identical `(len, modified)` checks required before a `.dem`
/// file is considered finished writing by CS2.
const REQUIRED_STABLE_CHECKS: u8 = 2;

/// Relative path from a Steam library root to the CS2 replays folder.
const CS2_REPLAYS_REL: &[&str] = &[
    "steamapps",
    "common",
    "Counter-Strike Global Offensive",
    "game",
    "csgo",
    "replays",
];

/// Snapshot of file size and modification timestamp used to detect active writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSignature {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy)]
struct PendingState {
    signature: FileSignature,
    stable_checks: u8,
}

/// Polls directories for `.dem` files and emits each file only once its
/// `(len, modified_time)` remains unchanged across 2 consecutive checks and `len > 0`.
#[derive(Debug, Default)]
pub struct StabilityTracker {
    pending: HashMap<PathBuf, PendingState>,
    processed: HashMap<PathBuf, FileSignature>,
}

impl StabilityTracker {
    /// Create a fresh stability tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed the tracker with pre-existing `.dem` files on startup.
    ///
    /// All existing non-empty `.dem` files are marked as processed so continuous watching
    /// only reacts to newly finished demos, EXCEPT the `backfill_newest` most recently
    /// modified files are returned immediately for optional backfill upload.
    pub fn seed_existing(&mut self, dirs: &[PathBuf], backfill_newest: usize) -> Vec<PathBuf> {
        let existing = list_demo_files_newest_first(dirs);
        let mut backfill = Vec::with_capacity(backfill_newest.min(existing.len()));

        for (idx, (path, sig)) in existing.into_iter().enumerate() {
            self.processed.insert(path.clone(), sig);
            if idx < backfill_newest {
                backfill.push(path);
            }
        }

        // Process oldest of the selected backfill window first so the newest match
        // lands at the very top of the library.
        backfill.reverse();
        backfill
    }

    /// Scan `dirs` once and return any `.dem` files that have just achieved write stability.
    pub fn scan_dirs(&mut self, dirs: &[PathBuf]) -> Vec<PathBuf> {
        let mut seen_now = HashSet::new();
        let mut ready = Vec::new();

        for dir in dirs {
            let Ok(read_dir) = fs::read_dir(dir) else {
                continue;
            };

            for entry in read_dir.flatten() {
                let path = entry.path();
                if !is_demo_file(&path) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() || meta.len() == 0 {
                    continue;
                }

                let sig = FileSignature {
                    len: meta.len(),
                    modified: meta.modified().ok(),
                };
                seen_now.insert(path.clone());

                if self.processed.get(&path) == Some(&sig) {
                    continue;
                }

                match self.pending.get_mut(&path) {
                    Some(state) if state.signature == sig => {
                        state.stable_checks = state.stable_checks.saturating_add(1);
                        if state.stable_checks >= REQUIRED_STABLE_CHECKS {
                            self.pending.remove(&path);
                            self.processed.insert(path.clone(), sig);
                            ready.push(path);
                        }
                    }
                    _ => {
                        self.pending.insert(
                            path,
                            PendingState {
                                signature: sig,
                                stable_checks: 1,
                            },
                        );
                    }
                }
            }
        }

        // Prune deleted files so tracking maps stay bounded.
        self.pending.retain(|p, _| seen_now.contains(p));
        self.processed.retain(|p, _| seen_now.contains(p));

        // Deterministic ordering (oldest mtime first so newest lands on top).
        ready.sort_by_key(|p| {
            let mtime = self
                .processed
                .get(p)
                .and_then(|s| s.modified)
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (mtime, p.clone())
        });
        ready
    }

    /// Remove a path from the processed set so it can be retried on a future scan
    /// (for example if a transient network upload failed).
    pub fn unmark_processed(&mut self, path: &Path) {
        self.processed.remove(path);
    }
}

/// Return all non-empty `.dem` files across `dirs`, ordered newest-modified first.
pub fn list_demo_files_newest_first(dirs: &[PathBuf]) -> Vec<(PathBuf, FileSignature)> {
    let mut files = Vec::new();
    let mut seen_paths = HashSet::new();

    for dir in dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !is_demo_file(&path) || !seen_paths.insert(path.clone()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            files.push((
                path,
                FileSignature {
                    len: meta.len(),
                    modified: meta.modified().ok(),
                },
            ));
        }
    }

    files.sort_by(|(p1, s1), (p2, s2)| {
        let t1 = s1.modified.unwrap_or(SystemTime::UNIX_EPOCH);
        let t2 = s2.modified.unwrap_or(SystemTime::UNIX_EPOCH);
        t2.cmp(&t1).then_with(|| p1.cmp(p2))
    });
    files
}

/// Returns `true` if `path` has a `.dem` extension (case-insensitive).
pub fn is_demo_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dem"))
}

/// Auto-detect existing CS2 `replays/` directories across Windows, Linux, and macOS,
/// including secondary Steam libraries parsed from `libraryfolders.vdf`.
pub fn detect_cs2_demo_dirs() -> Vec<PathBuf> {
    let steam_roots = default_steam_roots();
    detect_cs2_demo_dirs_from_roots(&steam_roots)
}

/// Discover existing CS2 `replays/` directories starting from a set of candidate Steam roots.
pub fn detect_cs2_demo_dirs_from_roots(steam_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut library_roots = Vec::new();
    let mut seen_libs = HashSet::new();

    for root in steam_roots {
        push_unique_path(&mut library_roots, &mut seen_libs, root.clone());

        for rel in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
            let vdf_path = root.join(rel);
            if let Ok(contents) = fs::read_to_string(&vdf_path) {
                for lib_path in parse_libraryfolders_vdf(&contents) {
                    push_unique_path(&mut library_roots, &mut seen_libs, lib_path);
                }
            }
        }
    }

    let mut replays_dirs = Vec::new();
    let mut seen_replays = HashSet::new();

    for lib in library_roots {
        let replays = cs2_replays_path(&lib);
        if replays.is_dir() {
            let canonical = fs::canonicalize(&replays).unwrap_or(replays);
            push_unique_path(&mut replays_dirs, &mut seen_replays, canonical);
        }
    }

    replays_dirs
}

/// Build `<steam_library_root>/steamapps/common/Counter-Strike Global Offensive/game/csgo/replays`.
pub fn cs2_replays_path(steam_library_root: &Path) -> PathBuf {
    let mut path = steam_library_root.to_path_buf();
    for segment in CS2_REPLAYS_REL {
        path.push(segment);
    }
    path
}

/// Parse Steam's `libraryfolders.vdf` (both modern `"path"` format and legacy numeric key format)
/// and return all discovered Steam library root paths, deduplicated in file order.
pub fn parse_libraryfolders_vdf(contents: &str) -> Vec<PathBuf> {
    let tokens = tokenize_vdf(contents);
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let mut depth: usize = 0;
    let mut i = 0;

    while i < tokens.len() {
        match &tokens[i] {
            VdfToken::OpenBrace => {
                depth += 1;
                i += 1;
            }
            VdfToken::CloseBrace => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            VdfToken::Str(key) => {
                if let Some(VdfToken::Str(val)) = tokens.get(i + 1) {
                    // Modern VDF: `"path" "D:\\SteamLibrary"` inside a numbered library block (depth >= 2).
                    let is_modern_path = key.eq_ignore_ascii_case("path") && !val.trim().is_empty();
                    // Legacy VDF: `"1" "E:\\SteamLibrary"` directly inside `"LibraryFolders"` (depth == 1).
                    let is_legacy_path = depth == 1
                        && key.chars().all(|c| c.is_ascii_digit())
                        && looks_like_filesystem_path(val);

                    if is_modern_path || is_legacy_path {
                        let candidate = PathBuf::from(val.trim());
                        push_unique_path(&mut paths, &mut seen, candidate);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
        }
    }

    paths
}

#[derive(Debug, PartialEq, Eq)]
enum VdfToken {
    OpenBrace,
    CloseBrace,
    Str(String),
}

fn tokenize_vdf(input: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '/' {
            chars.next();
            if chars.peek() == Some(&'/') {
                // Skip single-line `//` comment.
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            continue;
        }
        if ch == '{' {
            chars.next();
            tokens.push(VdfToken::OpenBrace);
            continue;
        }
        if ch == '}' {
            chars.next();
            tokens.push(VdfToken::CloseBrace);
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut s = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        match next {
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            other => {
                                s.push('\\');
                                s.push(other);
                            }
                        }
                    }
                } else if c == '"' {
                    break;
                } else {
                    s.push(c);
                }
            }
            tokens.push(VdfToken::Str(s));
            continue;
        }

        // Unquoted bare token.
        let mut s = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                break;
            }
            s.push(c);
            chars.next();
        }
        if !s.is_empty() {
            tokens.push(VdfToken::Str(s));
        }
    }

    tokens
}

fn looks_like_filesystem_path(val: &str) -> bool {
    let trimmed = val.trim();
    trimmed.starts_with('/')
        || trimmed.contains('\\')
        || trimmed.contains('/')
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':')
}

fn push_unique_path(out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, path: PathBuf) {
    if seen.insert(path.clone()) {
        out.push(path);
    }
}

fn default_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();

    #[cfg(target_os = "windows")]
    {
        for env_key in ["PROGRAMFILES(X86)", "PROGRAMFILES"] {
            if let Ok(base) = std::env::var(env_key) {
                if !base.trim().is_empty() {
                    push_unique_path(&mut roots, &mut seen, PathBuf::from(base).join("Steam"));
                }
            }
        }
        push_unique_path(
            &mut roots,
            &mut seen,
            PathBuf::from(r"C:\Program Files (x86)\Steam"),
        );
        push_unique_path(
            &mut roots,
            &mut seen,
            PathBuf::from(r"C:\Program Files\Steam"),
        );
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            push_unique_path(
                &mut roots,
                &mut seen,
                home.join("Library/Application Support/Steam"),
            );
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(home) = home_dir() {
            for rel in [
                ".local/share/Steam",
                ".steam/steam",
                ".steam/root",
                ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            ] {
                push_unique_path(&mut roots, &mut seen, home.join(rel));
            }
        }
    }

    roots
}

/// Resolve the user's home directory across Unix (`HOME`) and Windows (`USERPROFILE`).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Parse a comma-separated list of watch directories (e.g. from `WATCH_DIR` or `DESERT_WATCH_DIR`).
pub fn parse_watch_dir_list(raw: &str) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();
    for item in raw.split(',') {
        let trimmed = item.trim();
        if !trimmed.is_empty() {
            push_unique_path(&mut dirs, &mut seen, PathBuf::from(trimmed));
        }
    }
    dirs
}

/// Resolve configured watch directories from explicit paths and/or `auto_detect`.
pub fn resolve_watch_dirs(explicit_dirs: &[PathBuf], auto_detect: bool) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();

    for dir in explicit_dirs {
        push_unique_path(&mut dirs, &mut seen, dir.clone());
    }

    if auto_detect && dirs.is_empty() {
        for detected in detect_cs2_demo_dirs() {
            push_unique_path(&mut dirs, &mut seen, detected);
        }
    }

    dirs
}

/// Spawn the built-in background CS2 demo folder watcher inside `cs2-server`.
///
/// Newly stable `.dem` files are hashed (deduping via SHA-256), parsed directly via
/// `cs2-parser` + `cs2-analytics`, saved into `store` with `source = "auto"`, and
/// broadcast over SSE to connected web clients.
pub fn spawn_server_watcher(
    watch_dirs: Vec<PathBuf>,
    store: MatchStore,
    max_upload_bytes: usize,
    interval: Duration,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tracker = StabilityTracker::new();
        // If a watched folder already holds more than MAX_STORED_MATCHES legacy demos,
        // pre-mark the older overflow as seen so we only ingest the most recent window
        // plus any newly finished demos.
        for (idx, (path, sig)) in list_demo_files_newest_first(&watch_dirs)
            .into_iter()
            .enumerate()
        {
            if idx >= MAX_STORED_MATCHES {
                tracker.processed.insert(path, sig);
            }
        }
        let mut ticker = tokio::time::interval(interval.max(Duration::from_secs(1)));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        info!(
            dirs = ?watch_dirs,
            interval_secs = interval.as_secs(),
            "auto-watch enabled; monitoring directories for finished CS2 .dem files"
        );

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        info!("stopping server demo folder watcher");
                        break;
                    }
                }
                _ = ticker.tick() => {
                    let ready_paths = tracker.scan_dirs(&watch_dirs);
                    for path in ready_paths {
                        let store_clone = store.clone();
                        let path_for_log = path.clone();
                        let task = tokio::task::spawn_blocking(move || {
                            ingest_demo_file(&path, &store_clone, max_upload_bytes)
                        })
                        .await;

                        match task {
                            Ok(Ok(IngestOutcome::AlreadyStored { id })) => {
                                debug!(
                                    file = %path_for_log.display(),
                                    match_id = %id,
                                    "auto-watch skipped already-analyzed demo"
                                );
                            }
                            Ok(Ok(IngestOutcome::Stored {
                                id,
                                map_name,
                                score_a,
                                score_b,
                                parse_time_ms,
                            })) => {
                                info!(
                                    file = %path_for_log.display(),
                                    match_id = %id,
                                    map = %map_name,
                                    score = format!("{score_a}-{score_b}"),
                                    parse_time_ms,
                                    "auto-watch analyzed new CS2 demo"
                                );
                            }
                            Ok(Err(reason)) => {
                                warn!(
                                    file = %path_for_log.display(),
                                    error = %reason,
                                    "auto-watch could not analyze demo file"
                                );
                            }
                            Err(join_err) => {
                                warn!(
                                    file = %path_for_log.display(),
                                    error = %join_err,
                                    "auto-watch worker task panicked"
                                );
                            }
                        }
                    }
                }
            }
        }
    })
}

enum IngestOutcome {
    AlreadyStored {
        id: String,
    },
    Stored {
        id: String,
        map_name: String,
        score_a: u32,
        score_b: u32,
        parse_time_ms: u64,
    },
}

fn ingest_demo_file(
    path: &Path,
    store: &MatchStore,
    max_upload_bytes: usize,
) -> Result<IngestOutcome, String> {
    let meta = fs::metadata(path).map_err(|e| format!("failed reading metadata: {e}"))?;
    let file_len = meta.len();
    if file_len == 0 {
        return Err("demo file is empty".to_string());
    }
    if file_len as usize > max_upload_bytes {
        return Err(format!(
            "demo file ({file_len} bytes) exceeds max limit ({max_upload_bytes} bytes)"
        ));
    }

    let sha256 = sha256_file_hex(path).map_err(|e| format!("failed hashing demo: {e}"))?;
    if let Some(id) = store.find_id_by_sha256(&sha256) {
        return Ok(IngestOutcome::AlreadyStored { id });
    }

    let bytes = fs::read(path).map_err(|e| format!("failed reading demo bytes: {e}"))?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_filename)
        .unwrap_or_else(|| "auto.dem".to_string());

    let started = Instant::now();
    let parsed = cs2_parser::parse_demo_bytes(&bytes, &filename)
        .map_err(|e| format!("demo parse error: {e}"))?;
    let mut analysis = cs2_analytics::analyze_match(&parsed);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    analysis.match_info.parse_time_ms = elapsed_ms;
    if analysis.match_info.file_size_bytes == 0 {
        analysis.match_info.file_size_bytes = bytes.len() as u64;
    }
    if analysis.match_info.filename.trim().is_empty() {
        analysis.match_info.filename = filename;
    }
    analysis.match_info.is_sample = false;

    let (summary, _, _) = store
        .insert(&sha256, &analysis, "auto")
        .map_err(|e| format!("failed storing match: {e}"))?;

    Ok(IngestOutcome::Stored {
        id: summary.id,
        map_name: summary.map_name,
        score_a: summary.team_a_score,
        score_b: summary.team_b_score,
        parse_time_ms: elapsed_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "desert_watcher_test_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parses_modern_and_legacy_steam_libraryfolders_vdf() {
        let modern_vdf = r#"
// Steam library folders
"libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
        "label"     ""
        "contentid" "123456"
        "totalsize" "0"
        "apps"
        {
            "730"   "38912341234"
        }
    }
    "1"
    {
        "path"      "D:\\Games\\SteamLibrary"
        "label"     "NVMe"
    }
    "2"
    {
        "path"      "/mnt/fast-ssd/SteamLibrary"
    }
}
"#;

        let libs = parse_libraryfolders_vdf(modern_vdf);
        assert_eq!(
            libs,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\Games\SteamLibrary"),
                PathBuf::from("/mnt/fast-ssd/SteamLibrary"),
            ]
        );

        let legacy_vdf = r#"
"LibraryFolders"
{
    "TimeNextStatsReport"   "1600000000"
    "ContentStatsID"        "-99999"
    "1"                     "E:\\SteamGames"
    "2"                     "/media/user/games/steam"
}
"#;
        let legacy_libs = parse_libraryfolders_vdf(legacy_vdf);
        assert_eq!(
            legacy_libs,
            vec![
                PathBuf::from(r"E:\SteamGames"),
                PathBuf::from("/media/user/games/steam"),
            ]
        );
    }

    #[test]
    fn detects_cs2_replays_across_primary_and_vdf_secondary_libraries() {
        let root = temp_dir("vdf_detect");
        let primary_steam = root.join("steam_primary");
        let secondary_lib = root.join("secondary_ssd");

        let primary_replays = cs2_replays_path(&primary_steam);
        let secondary_replays = cs2_replays_path(&secondary_lib);
        fs::create_dir_all(&primary_replays).unwrap();
        fs::create_dir_all(&secondary_replays).unwrap();

        let vdf = format!(
            "\"libraryfolders\"\n{{\n  \"0\"\n  {{\n    \"path\" \"{}\"\n  }}\n  \"1\"\n  {{\n    \"path\" \"{}\"\n  }}\n}}\n",
            primary_steam.display().to_string().replace('\\', "\\\\"),
            secondary_lib.display().to_string().replace('\\', "\\\\"),
        );
        fs::create_dir_all(primary_steam.join("steamapps")).unwrap();
        fs::write(primary_steam.join("steamapps/libraryfolders.vdf"), vdf).unwrap();

        let detected = detect_cs2_demo_dirs_from_roots(&[primary_steam]);
        assert_eq!(detected.len(), 2);
        assert!(detected.contains(&fs::canonicalize(&primary_replays).unwrap()));
        assert!(detected.contains(&fs::canonicalize(&secondary_replays).unwrap()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stability_tracker_waits_for_two_consecutive_unchanged_checks() {
        let dir = temp_dir("stability");
        let mut tracker = StabilityTracker::new();

        // Empty .dem file should be ignored completely.
        let empty_demo = dir.join("empty.dem");
        fs::write(&empty_demo, b"").unwrap();
        assert!(tracker.scan_dirs(std::slice::from_ref(&dir)).is_empty());

        // Non-.dem files are ignored.
        fs::write(dir.join("notes.txt"), b"hello").unwrap();

        // Active write: appears with 10 bytes on scan 1 -> NOT emitted yet.
        let live_demo = dir.join("match_01.dem");
        fs::write(&live_demo, b"0123456789").unwrap();
        assert!(tracker.scan_dirs(std::slice::from_ref(&dir)).is_empty());

        // File grows before scan 2 -> resets stability counter, still NOT emitted!
        fs::write(&live_demo, b"0123456789abcdef").unwrap();
        assert!(tracker.scan_dirs(std::slice::from_ref(&dir)).is_empty());

        // Unchanged on scan 3 -> 2 consecutive identical checks -> emitted!
        let ready = tracker.scan_dirs(std::slice::from_ref(&dir));
        assert_eq!(ready, vec![live_demo.clone()]);

        // Subsequent scan with unchanged file -> NOT emitted again!
        assert!(tracker.scan_dirs(std::slice::from_ref(&dir)).is_empty());

        // If overwritten with new content, requires 2 stable checks again.
        fs::write(&live_demo, b"0123456789abcdef_new_bytes").unwrap();
        assert!(tracker.scan_dirs(std::slice::from_ref(&dir)).is_empty());
        let ready_again = tracker.scan_dirs(std::slice::from_ref(&dir));
        assert_eq!(ready_again, vec![live_demo]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn seed_existing_skips_preexisting_or_returns_backfill_window() {
        let dir = temp_dir("seed");
        let d1 = dir.join("a.dem");
        let d2 = dir.join("b.dem");
        let d3 = dir.join("c.dem");
        fs::write(&d1, b"demo-a").unwrap();
        fs::write(&d2, b"demo-b").unwrap();
        fs::write(&d3, b"demo-c").unwrap();

        // Backfill 0 marks all existing as already seen.
        let mut t0 = StabilityTracker::new();
        assert!(t0.seed_existing(std::slice::from_ref(&dir), 0).is_empty());
        assert!(t0.scan_dirs(std::slice::from_ref(&dir)).is_empty());
        assert!(t0.scan_dirs(std::slice::from_ref(&dir)).is_empty());

        // Backfill 2 returns 2 files and marks all 3 as seen.
        let mut t2 = StabilityTracker::new();
        let backfill = t2.seed_existing(std::slice::from_ref(&dir), 2);
        assert_eq!(backfill.len(), 2);
        assert!(t2.scan_dirs(std::slice::from_ref(&dir)).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
