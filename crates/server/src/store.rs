//! Persistent Match Library with SHA-256 deduplication, bounded retention, and live SSE broadcasts.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use cs2_core::MatchAnalysis;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::warn;

/// Default maximum number of analyzed matches retained in the library.
pub const MAX_STORED_MATCHES: usize = 50;
/// Default directory for persisted match library files.
pub const DEFAULT_DATA_DIR: &str = "./.desert-data";
/// Capacity of the broadcast channel for live SSE match notifications.
const EVENT_CHANNEL_CAPACITY: usize = 64;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Compact summary metadata stored for each analyzed match in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchSummary {
    pub id: String,
    pub sha256: String,
    pub uploaded_at: u64,
    pub filename: String,
    pub map_name: String,
    pub team_a_name: String,
    pub team_a_score: u32,
    pub team_b_name: String,
    pub team_b_score: u32,
    pub total_rounds: u32,
    pub source: String,
}

impl MatchSummary {
    fn from_analysis(
        id: String,
        sha256: String,
        uploaded_at: u64,
        analysis: &MatchAnalysis,
        source: &str,
    ) -> Self {
        let info = &analysis.match_info;
        Self {
            id,
            sha256,
            uploaded_at,
            filename: info.filename.clone(),
            map_name: info.map_name.clone(),
            team_a_name: info.team_a.name.clone(),
            team_a_score: info.team_a.score,
            team_b_name: info.team_b.name.clone(),
            team_b_score: info.team_b.score,
            total_rounds: info.total_rounds,
            source: normalize_source(source).to_string(),
        }
    }
}

/// Normalize an upload source tag to either `"auto"` or `"upload"`.
pub fn normalize_source(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("auto") {
        "auto"
    } else {
        "upload"
    }
}

/// Thread-safe Match Library supporting optional disk persistence and live SSE event broadcasting.
#[derive(Debug, Clone)]
pub struct MatchStore {
    inner: Arc<MatchStoreInner>,
}

#[derive(Debug)]
struct MatchStoreInner {
    data_dir: Option<PathBuf>,
    max_matches: usize,
    state: RwLock<StoreState>,
    events_tx: broadcast::Sender<MatchSummary>,
}

#[derive(Debug, Default)]
struct StoreState {
    /// Stored matches ordered newest-first.
    entries: Vec<MatchSummary>,
    /// Lowercase SHA-256 hex -> match ID for O(1) deduplication.
    by_sha256: HashMap<String, String>,
    /// Cached serialized `MatchAnalysis` JSON bytes keyed by match ID.
    payloads: HashMap<String, Bytes>,
}

impl MatchStore {
    /// Create a purely in-memory match store (useful for unit tests and ephemeral runs).
    pub fn in_memory() -> Self {
        Self::in_memory_with_capacity(MAX_STORED_MATCHES)
    }

    /// Create an in-memory match store with a custom maximum retained match count.
    pub fn in_memory_with_capacity(max_matches: usize) -> Self {
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            inner: Arc::new(MatchStoreInner {
                data_dir: None,
                max_matches: max_matches.max(1),
                state: RwLock::new(StoreState::default()),
                events_tx,
            }),
        }
    }

    /// Open (or initialize) a disk-backed match store at `data_dir`.
    pub fn open(data_dir: impl Into<PathBuf>) -> io::Result<Self> {
        Self::open_with_capacity(data_dir, MAX_STORED_MATCHES)
    }

    /// Open (or initialize) a disk-backed match store with a custom retention limit.
    pub fn open_with_capacity(
        data_dir: impl Into<PathBuf>,
        max_matches: usize,
    ) -> io::Result<Self> {
        let data_dir = data_dir.into();
        let max_matches = max_matches.max(1);
        fs::create_dir_all(matches_dir(&data_dir))?;

        let mut state = StoreState::default();
        let index_path = index_file(&data_dir);
        if index_path.exists() {
            match fs::read(&index_path) {
                Ok(raw) => match serde_json::from_slice::<Vec<MatchSummary>>(&raw) {
                    Ok(mut loaded) => {
                        let mut seen_ids = HashMap::new();
                        loaded.retain(|entry| {
                            if !is_safe_id(&entry.id) {
                                return false;
                            }
                            let sha = normalize_sha256(&entry.sha256);
                            if sha.is_empty() || seen_ids.contains_key(&entry.id) {
                                return false;
                            }
                            let file_exists = match_file(&data_dir, &entry.id).is_file();
                            if file_exists {
                                seen_ids.insert(entry.id.clone(), ());
                            }
                            file_exists
                        });
                        if loaded.len() > max_matches {
                            for evicted in loaded.drain(max_matches..) {
                                let _ = fs::remove_file(match_file(&data_dir, &evicted.id));
                            }
                        }
                        for entry in &mut loaded {
                            entry.sha256 = normalize_sha256(&entry.sha256);
                            state
                                .by_sha256
                                .insert(entry.sha256.clone(), entry.id.clone());
                        }
                        state.entries = loaded;
                    }
                    Err(err) => {
                        warn!(
                            path = %index_path.display(),
                            error = %err,
                            "ignoring corrupt match library index; starting fresh"
                        );
                    }
                },
                Err(err) => {
                    warn!(
                        path = %index_path.display(),
                        error = %err,
                        "failed reading match library index; starting fresh"
                    );
                }
            }
        }

        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Ok(Self {
            inner: Arc::new(MatchStoreInner {
                data_dir: Some(data_dir),
                max_matches,
                state: RwLock::new(state),
                events_tx,
            }),
        })
    }

    /// Subscribe to live [`MatchSummary`] notifications for newly stored matches.
    pub fn subscribe(&self) -> broadcast::Receiver<MatchSummary> {
        self.inner.events_tx.subscribe()
    }

    /// List all stored matches ordered newest-first.
    pub fn list(&self) -> Vec<MatchSummary> {
        let guard = self.inner.state.read().expect("match store lock poisoned");
        guard.entries.clone()
    }

    /// Return the match ID if a demo with the given SHA-256 hex digest is already stored.
    pub fn find_id_by_sha256(&self, sha256: &str) -> Option<String> {
        let key = normalize_sha256(sha256);
        if key.is_empty() {
            return None;
        }
        let guard = self.inner.state.read().expect("match store lock poisoned");
        guard.by_sha256.get(&key).cloned()
    }

    /// Look up serialized `MatchAnalysis` JSON bytes by match ID.
    pub fn get_json_bytes(&self, id: &str) -> io::Result<Option<Bytes>> {
        if !is_safe_id(id) {
            return Ok(None);
        }

        {
            let guard = self.inner.state.read().expect("match store lock poisoned");
            if let Some(cached) = guard.payloads.get(id) {
                return Ok(Some(cached.clone()));
            }
            if !guard.entries.iter().any(|entry| entry.id == id) {
                return Ok(None);
            }
        }

        let Some(data_dir) = &self.inner.data_dir else {
            return Ok(None);
        };

        let path = match_file(data_dir, id);
        match fs::read(&path) {
            Ok(raw) => {
                let bytes = Bytes::from(raw);
                let mut guard = self.inner.state.write().expect("match store lock poisoned");
                if guard.entries.iter().any(|entry| entry.id == id) {
                    guard.payloads.insert(id.to_string(), bytes.clone());
                    Ok(Some(bytes))
                } else {
                    Ok(None)
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Look up both [`MatchSummary`] and serialized JSON bytes for an already-stored SHA-256.
    pub fn get_by_sha256_json_bytes(
        &self,
        sha256: &str,
    ) -> io::Result<Option<(MatchSummary, Bytes)>> {
        let key = normalize_sha256(sha256);
        if key.is_empty() {
            return Ok(None);
        }

        let summary = {
            let guard = self.inner.state.read().expect("match store lock poisoned");
            let Some(id) = guard.by_sha256.get(&key) else {
                return Ok(None);
            };
            let Some(entry) = guard.entries.iter().find(|e| &e.id == id).cloned() else {
                return Ok(None);
            };
            if let Some(bytes) = guard.payloads.get(id).cloned() {
                return Ok(Some((entry, bytes)));
            }
            entry
        };

        match self.get_json_bytes(&summary.id)? {
            Some(bytes) => Ok(Some((summary, bytes))),
            None => Ok(None),
        }
    }

    /// Store an analyzed match keyed by raw demo SHA-256 hex.
    ///
    /// Returns `(summary, serialized_json_bytes, inserted_new)`:
    /// - If `sha256` already exists, returns the existing entry without duplicating or broadcasting.
    /// - Otherwise persists the match, evicts oldest entries beyond capacity, and broadcasts
    ///   a `new_match` event to all SSE subscribers.
    pub fn insert(
        &self,
        sha256: &str,
        analysis: &MatchAnalysis,
        source: &str,
    ) -> io::Result<(MatchSummary, Bytes, bool)> {
        let sha_key = normalize_sha256(sha256);
        let serialized = Bytes::from(
            serde_json::to_vec(analysis).map_err(|err| io::Error::other(err.to_string()))?,
        );

        let mut guard = self.inner.state.write().expect("match store lock poisoned");

        if let Some(existing_id) = guard.by_sha256.get(&sha_key).cloned() {
            if let Some(existing_summary) =
                guard.entries.iter().find(|e| e.id == existing_id).cloned()
            {
                let payload = if let Some(cached) = guard.payloads.get(&existing_id) {
                    cached.clone()
                } else if let Some(data_dir) = &self.inner.data_dir {
                    match fs::read(match_file(data_dir, &existing_id)) {
                        Ok(raw) => {
                            let bytes = Bytes::from(raw);
                            guard.payloads.insert(existing_id.clone(), bytes.clone());
                            bytes
                        }
                        Err(_) => serialized,
                    }
                } else {
                    serialized
                };
                return Ok((existing_summary, payload, false));
            }
        }

        let id = derive_unique_id(&sha_key, &guard.entries);
        let uploaded_at = unix_timestamp_secs();
        let summary = MatchSummary::from_analysis(id.clone(), sha_key.clone(), uploaded_at, analysis, source);

        if let Some(data_dir) = &self.inner.data_dir {
            write_atomic(&match_file(data_dir, &id), &serialized)?;
        }

        guard.entries.insert(0, summary.clone());
        guard.by_sha256.insert(sha_key, id.clone());
        guard.payloads.insert(id, serialized.clone());

        let mut evicted_ids = Vec::new();
        while guard.entries.len() > self.inner.max_matches {
            if let Some(evicted) = guard.entries.pop() {
                guard.by_sha256.remove(&evicted.sha256);
                guard.payloads.remove(&evicted.id);
                evicted_ids.push(evicted.id);
            }
        }

        if let Some(data_dir) = &self.inner.data_dir {
            let index_bytes = serde_json::to_vec_pretty(&guard.entries)
                .map_err(|err| io::Error::other(err.to_string()))?;
            write_atomic(&index_file(data_dir), &index_bytes)?;
            for evicted_id in evicted_ids {
                let _ = fs::remove_file(match_file(data_dir, &evicted_id));
            }
        }

        drop(guard);

        // Best-effort broadcast; zero active SSE listeners is completely normal.
        let _ = self.inner.events_tx.send(summary.clone());

        Ok((summary, serialized, true))
    }

    /// Delete a match by ID from memory and disk. Returns `true` if a match was deleted.
    pub fn delete(&self, id: &str) -> io::Result<bool> {
        if !is_safe_id(id) {
            return Ok(false);
        }

        let mut guard = self.inner.state.write().expect("match store lock poisoned");
        let Some(pos) = guard.entries.iter().position(|e| e.id == id) else {
            return Ok(false);
        };

        let removed = guard.entries.remove(pos);
        guard.by_sha256.remove(&removed.sha256);
        guard.payloads.remove(&removed.id);

        if let Some(data_dir) = &self.inner.data_dir {
            let _ = fs::remove_file(match_file(data_dir, &removed.id));
            let index_bytes = serde_json::to_vec_pretty(&guard.entries)
                .map_err(|err| io::Error::other(err.to_string()))?;
            write_atomic(&index_file(data_dir), &index_bytes)?;
        }

        Ok(true)
    }

    /// Number of matches currently retained in the store.
    pub fn len(&self) -> usize {
        let guard = self.inner.state.read().expect("match store lock poisoned");
        guard.entries.len()
    }

    /// Returns `true` if no matches are stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn normalize_sha256(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn derive_unique_id(sha_hex: &str, existing: &[MatchSummary]) -> String {
    let base_len = sha_hex.len().min(16);
    let candidate = if base_len > 0 && is_safe_id(&sha_hex[..base_len]) {
        sha_hex[..base_len].to_string()
    } else {
        format!("m{}", unix_timestamp_secs())
    };

    if !existing.iter().any(|e| e.id == candidate) {
        return candidate;
    }

    // Extremely rare prefix collision fallback: extend up to full digest or append counter.
    let extended_len = sha_hex.len().min(32);
    if extended_len > base_len && is_safe_id(&sha_hex[..extended_len]) {
        let ext = sha_hex[..extended_len].to_string();
        if !existing.iter().any(|e| e.id == ext) {
            return ext;
        }
    }

    for suffix in 1u64.. {
        let fallback = format!("{candidate}_{suffix}");
        if !existing.iter().any(|e| e.id == fallback) {
            return fallback;
        }
    }
    unreachable!()
}

fn index_file(data_dir: &Path) -> PathBuf {
    data_dir.join("index.json")
}

fn matches_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("matches")
}

fn match_file(data_dir: &Path, id: &str) -> PathBuf {
    matches_dir(data_dir).join(format!("{id}.json"))
}

/// Atomically write `contents` to `path` via a sibling temporary file + rename.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data");
    let tmp_path = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    fs::write(&tmp_path, contents)?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        // Windows rename fails if destination already exists; fall back cleanly.
        let _ = fs::remove_file(path);
        if let Err(err2) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            if err2.kind() == io::ErrorKind::NotFound {
                return Err(err);
            }
            return Err(err2);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sha256::sha256_hex;
    use cs2_core::{MatchInfo, Side, TeamSummary};

    fn make_analysis(filename: &str, map: &str, score_a: u32, score_b: u32) -> MatchAnalysis {
        MatchAnalysis {
            match_info: MatchInfo {
                filename: filename.to_string(),
                map_name: map.to_string(),
                total_rounds: score_a + score_b,
                duration_seconds: 1800.0,
                parse_time_ms: 120,
                file_size_bytes: 50_000_000,
                is_sample: false,
                team_a: TeamSummary {
                    name: "Team Alpha".to_string(),
                    score: score_a,
                    first_half_score: score_a.min(12),
                    second_half_score: score_a.saturating_sub(12),
                    starting_side: Side::Ct,
                },
                team_b: TeamSummary {
                    name: "Team Beta".to_string(),
                    score: score_b,
                    first_half_score: score_b.min(12),
                    second_half_score: score_b.saturating_sub(12),
                    starting_side: Side::T,
                },
            },
            players: Vec::new(),
            aim_stats: Vec::new(),
            rounds: Vec::new(),
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "desert_store_test_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn disk_persistence_dedup_eviction_and_delete() {
        let dir = temp_dir("persist");
        let store = MatchStore::open_with_capacity(&dir, 3).expect("open store");
        let mut rx = store.subscribe();

        let sha1 = sha256_hex(b"demo-1");
        let sha2 = sha256_hex(b"demo-2");
        let sha3 = sha256_hex(b"demo-3");
        let sha4 = sha256_hex(b"demo-4");

        let (s1, bytes1, inserted1) = store
            .insert(&sha1, &make_analysis("m1.dem", "de_mirage", 13, 9), "upload")
            .expect("insert 1");
        assert!(inserted1);
        assert_eq!(s1.source, "upload");
        assert_eq!(rx.try_recv().expect("event 1").id, s1.id);

        // Duplicate SHA-256 (even uppercase) returns existing without inserting or broadcasting
        let (s1_dup, bytes1_dup, inserted_dup) = store
            .insert(
                &sha1.to_ascii_uppercase(),
                &make_analysis("renamed.dem", "de_dust2", 16, 14),
                "auto",
            )
            .expect("insert dup");
        assert!(!inserted_dup);
        assert_eq!(s1_dup.id, s1.id);
        assert_eq!(s1_dup.filename, "m1.dem");
        assert_eq!(bytes1, bytes1_dup);
        assert!(rx.try_recv().is_err(), "duplicate must not emit SSE event");

        let (s2, _, _) = store
            .insert(&sha2, &make_analysis("m2.dem", "de_inferno", 13, 11), "auto")
            .expect("insert 2");
        assert_eq!(s2.source, "auto");
        let (s3, _, _) = store
            .insert(&sha3, &make_analysis("m3.dem", "de_anubis", 13, 7), "auto")
            .expect("insert 3");
        let (s4, _, _) = store
            .insert(&sha4, &make_analysis("m4.dem", "de_ancient", 13, 10), "upload")
            .expect("insert 4");

        // Capacity is 3 -> oldest (s1) evicted cleanly from memory and disk
        let list = store.list();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, s4.id);
        assert_eq!(list[1].id, s3.id);
        assert_eq!(list[2].id, s2.id);
        assert!(store.find_id_by_sha256(&sha1).is_none());
        assert!(!match_file(&dir, &s1.id).exists());

        // Re-open from disk and confirm persistence
        let reopened = MatchStore::open_with_capacity(&dir, 3).expect("reopen store");
        let reopened_list = reopened.list();
        assert_eq!(reopened_list.len(), 3);
        assert_eq!(reopened_list[0].id, s4.id);
        assert_eq!(reopened.find_id_by_sha256(&sha2), Some(s2.id.clone()));

        let loaded_bytes = reopened
            .get_json_bytes(&s3.id)
            .expect("read match 3")
            .expect("match 3 exists");
        let parsed: MatchAnalysis = serde_json::from_slice(&loaded_bytes).expect("valid JSON");
        assert_eq!(parsed.match_info.map_name, "de_anubis");

        // Delete persists across reopens
        assert!(reopened.delete(&s3.id).expect("delete 3"));
        assert!(!reopened.delete(&s3.id).expect("delete 3 again"));
        assert!(!match_file(&dir, &s3.id).exists());

        let reopened2 = MatchStore::open_with_capacity(&dir, 3).expect("reopen after delete");
        assert_eq!(reopened2.len(), 2);
        assert!(reopened2.get_json_bytes(&s3.id).expect("get deleted").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_ids() {
        let store = MatchStore::in_memory();
        assert!(store.get_json_bytes("../index").expect("safe").is_none());
        assert!(!store.delete("../../etc/passwd").expect("safe"));
    }
}
