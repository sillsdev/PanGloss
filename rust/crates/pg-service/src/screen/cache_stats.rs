//! Count-only sidecar summary (`<key>.pgss`) for plain screen cache entries.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use super::cache::{
    cache_key, entry_path_for, evict_lru, is_hex64, sweep_stale_tmp, touch_mtime,
    CascadeCacheConfig, ROOT_MARKER, TMP_SEQ,
};

/// Minimum words screened in one plain run before zero rejections permit skipping later runs.
pub const ZERO_REJECT_MIN_WORDS: u64 = 1_000;

const STATS_ENTRY_EXT: &str = ".pgss";
const STATS_VERSION: u32 = 1;
const MAX_STATS_BYTES: u64 = 4_096;

/// Count-only summary recorded beside a plain screen cache entry; never holds wordforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlainScreenStats {
    pub version: u32,
    pub words_screened: u64,
    pub words_rejected: u64,
}

impl PlainScreenStats {
    /// Builds a versioned count-only summary for one completed plain screen run.
    pub const fn new(words_screened: u64, words_rejected: u64) -> Self {
        Self {
            version: STATS_VERSION,
            words_screened,
            words_rejected,
        }
    }

    /// True when these counts qualify to skip building and loading the plain screen.
    pub const fn should_skip(self) -> bool {
        self.version == STATS_VERSION
            && self.words_screened >= ZERO_REJECT_MIN_WORDS
            && self.words_rejected == 0
    }
}

/// Computes the plain-screen stats cache key matching the plain `.pgcl` layer cache entry.
pub fn plain_screen_stats_key(grammar_sha256: &str, build_limits: (u64, u64)) -> Option<String> {
    cache_key(grammar_sha256, build_limits, None)
}

pub(super) fn is_stats_entry_name(name: &str) -> bool {
    name.strip_suffix(STATS_ENTRY_EXT).is_some_and(is_hex64)
}

pub(super) fn is_stats_tmp_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".tmp") else {
        return false;
    };
    stem.split_once('.')
        .is_some_and(|(key, rest)| is_hex64(key) && rest.starts_with("pgss."))
}

/// Reads the count-only summary beside the plain `.pgcl` entry; corrupt or unreadable files yield `None`.
pub fn load_plain_screen_stats(
    config: &CascadeCacheConfig,
    build_limits: (u64, u64),
) -> Option<PlainScreenStats> {
    let key = plain_screen_stats_key(&config.grammar_sha256, build_limits)?;
    load_stats_by_key(config, &key)
}

fn load_stats_by_key(config: &CascadeCacheConfig, key: &str) -> Option<PlainScreenStats> {
    let path = entry_path_for(&config.dir, key, STATS_ENTRY_EXT);
    let file = File::open(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_STATS_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_STATS_BYTES {
        return None;
    }
    let stats: PlainScreenStats = serde_json::from_slice(&bytes).ok()?;
    if stats.version != STATS_VERSION {
        return None;
    }
    touch_mtime(&path);
    Some(stats)
}

/// Persists plain screen counts when at least `ZERO_REJECT_MIN_WORDS` were screened, or when a rejection clears a stale skip record.
pub fn record_plain_screen_stats(
    config: &CascadeCacheConfig,
    build_limits: (u64, u64),
    words_screened: u64,
    words_rejected: u64,
) -> bool {
    let Some(key) = plain_screen_stats_key(&config.grammar_sha256, build_limits) else {
        return false;
    };
    record_stats_by_key(config, &key, words_screened, words_rejected)
}

fn record_stats_by_key(
    config: &CascadeCacheConfig,
    key: &str,
    words_screened: u64,
    words_rejected: u64,
) -> bool {
    if words_screened < ZERO_REJECT_MIN_WORDS {
        let clears_skip = words_rejected > 0
            && load_stats_by_key(config, key).is_some_and(PlainScreenStats::should_skip);
        if !clears_skip {
            return false;
        }
    }
    let stats = PlainScreenStats::new(words_screened, words_rejected);
    let Ok(bytes) = serde_json::to_vec(&stats) else {
        return false;
    };
    write_stats_atomic(config, key, &bytes)
}

fn write_stats_atomic(config: &CascadeCacheConfig, key: &str, bytes: &[u8]) -> bool {
    if bytes.len() as u64 > config.max_bytes {
        return false;
    }
    if fs::create_dir_all(&config.dir).is_err() {
        return false;
    }
    let marker = config.dir.join(ROOT_MARKER);
    if !marker.exists() {
        let _ = fs::write(&marker, b"");
    }
    sweep_stale_tmp(&config.dir);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_path = config.dir.join(format!(
        "{key}{STATS_ENTRY_EXT}.{}-{nanos}-{seq}.tmp",
        std::process::id()
    ));
    let write_ok = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        Ok(())
    })();
    if write_ok.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    let dest = entry_path_for(&config.dir, key, STATS_ENTRY_EXT);
    if fs::rename(&tmp_path, &dest).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    evict_lru(&config.dir, &dest, config.max_bytes);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::time::Duration;

    const LIMITS: (u64, u64) = (1 << 30, 1_000_000);

    #[test]
    fn stats_record_threshold_and_zero_reject_rule() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));

        assert!(!record_plain_screen_stats(
            &config,
            LIMITS,
            ZERO_REJECT_MIN_WORDS - 1,
            0
        ));
        assert_eq!(load_plain_screen_stats(&config, LIMITS), None);

        assert!(record_plain_screen_stats(
            &config,
            LIMITS,
            ZERO_REJECT_MIN_WORDS,
            0
        ));
        let loaded = load_plain_screen_stats(&config, LIMITS).unwrap();
        assert_eq!(loaded, PlainScreenStats::new(ZERO_REJECT_MIN_WORDS, 0));
        assert!(loaded.should_skip());

        // Verify the persisted JSON contains only version and the two counts.
        let key = plain_screen_stats_key(&config.grammar_sha256, LIMITS).unwrap();
        let path = entry_path_for(dir.path(), &key, STATS_ENTRY_EXT);
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 3);
        assert!(obj.contains_key("version"));
        assert!(obj.contains_key("words_screened"));
        assert!(obj.contains_key("words_rejected"));

        // Reading a valid record refreshes its mtime for LRU eviction.
        let old = SystemTime::now() - Duration::from_secs(7200);
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(load_plain_screen_stats(&config, LIMITS).is_some());
        assert!(fs::metadata(&path).unwrap().modified().unwrap() > old);

        // A small zero-reject run leaves the existing record untouched.
        assert!(!record_plain_screen_stats(&config, LIMITS, 12, 0));
        assert!(load_plain_screen_stats(&config, LIMITS)
            .unwrap()
            .should_skip());

        // A large run with at least one rejection disables skipping.
        assert!(record_plain_screen_stats(
            &config,
            LIMITS,
            ZERO_REJECT_MIN_WORDS,
            1
        ));
        let rejected = load_plain_screen_stats(&config, LIMITS).unwrap();
        assert!(!rejected.should_skip());

        // Re-enable skip, then prove a small run observing a rejection clears it.
        assert!(record_plain_screen_stats(
            &config,
            LIMITS,
            ZERO_REJECT_MIN_WORDS + 50,
            0
        ));
        assert!(load_plain_screen_stats(&config, LIMITS)
            .unwrap()
            .should_skip());
        assert!(record_plain_screen_stats(&config, LIMITS, 10, 1));
        assert!(!load_plain_screen_stats(&config, LIMITS)
            .unwrap()
            .should_skip());
    }

    #[test]
    fn stats_key_matches_plain_pgcl_and_invalidates_on_grammar_or_limits() {
        let dir = tempfile::tempdir().unwrap();
        let config_a = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let config_b = CascadeCacheConfig::new(dir.path().to_path_buf(), "b".repeat(64));
        let other_limits = (LIMITS.0 - 1, LIMITS.1);
        let other_steps = (LIMITS.0, LIMITS.1 - 1);

        assert_eq!(
            plain_screen_stats_key(&config_a.grammar_sha256, LIMITS),
            cache_key(&config_a.grammar_sha256, LIMITS, None)
        );
        assert!(record_plain_screen_stats(
            &config_a,
            LIMITS,
            ZERO_REJECT_MIN_WORDS,
            0
        ));
        assert!(load_plain_screen_stats(&config_a, LIMITS)
            .unwrap()
            .should_skip());
        assert_eq!(load_plain_screen_stats(&config_b, LIMITS), None);
        assert_eq!(load_plain_screen_stats(&config_a, other_limits), None);
        assert_eq!(load_plain_screen_stats(&config_a, other_steps), None);
    }

    #[test]
    fn corrupt_wrong_version_extra_field_oversized_and_dir_records_read_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let key = plain_screen_stats_key(&config.grammar_sha256, LIMITS).unwrap();
        let path = entry_path_for(dir.path(), &key, STATS_ENTRY_EXT);

        let bad_payloads = [
            b"{not json".to_vec(),
            b"".to_vec(),
            br#"{"version":2,"words_screened":1000,"words_rejected":0}"#.to_vec(),
            br#"{"version":1,"words_screened":1000,"words_rejected":0,"words":["kat"]}"#.to_vec(),
            vec![b' '; (MAX_STATS_BYTES as usize) + 1],
        ];
        for payload in bad_payloads {
            fs::write(&path, payload).unwrap();
            assert_eq!(load_plain_screen_stats(&config, LIMITS), None);
        }

        // Recovery overwrites a corrupt record cleanly.
        assert!(record_plain_screen_stats(
            &config,
            LIMITS,
            ZERO_REJECT_MIN_WORDS,
            0
        ));
        assert!(load_plain_screen_stats(&config, LIMITS)
            .unwrap()
            .should_skip());

        // A directory in place of the stats file reads as absent without panicking.
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(load_plain_screen_stats(&config, LIMITS), None);
    }

    #[test]
    fn stale_pgss_tmp_files_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let old_tmp = dir
            .path()
            .join(format!("{}.pgss.1-2-0.tmp", "a".repeat(64)));
        let fresh_tmp = dir
            .path()
            .join(format!("{}.pgss.1-2-1.tmp", "b".repeat(64)));
        let foreign_tmp = dir.path().join("other.tmp");
        for p in [&old_tmp, &fresh_tmp, &foreign_tmp] {
            fs::write(p, b"tmp").unwrap();
        }
        let two_hours_ago = SystemTime::now() - Duration::from_secs(7200);
        OpenOptions::new()
            .write(true)
            .open(&old_tmp)
            .unwrap()
            .set_modified(two_hours_ago)
            .unwrap();
        OpenOptions::new()
            .write(true)
            .open(&foreign_tmp)
            .unwrap()
            .set_modified(two_hours_ago)
            .unwrap();

        sweep_stale_tmp(dir.path());
        assert!(!old_tmp.exists(), "stale pgss tmp swept");
        assert!(fresh_tmp.is_file(), "fresh pgss tmp kept");
        assert!(foreign_tmp.is_file(), "unrelated tmp kept");
    }
}
