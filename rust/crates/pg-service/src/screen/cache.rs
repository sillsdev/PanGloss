//! Explicit opt-in disk cache for compiled `CascadeLayers` (`pangloss screen --cache-dir`).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pg_cascade::layer::{ReduceCaps, Token};
use pg_cascade::screen::{Screen, ScreenCaps};
use pg_cascade::{CascadeLayers, DecodeLimits, CASCADE_CODEC_VERSION, SCREEN_CODEC_VERSION};
use pg_foma::cascade_intersect::{OpCaps, TemplateStage, FOMA_BUILD_UNITS};
use sha2::{Digest, Sha256};

/// Default disk budget for `--cache-dir`: 256 MiB, matching `batch --result-cache`.
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;

pub(super) const ROOT_MARKER: &str = ".pangloss-screen-cache";
const ENTRY_EXT: &str = ".pgcl";
const SCREEN_ENTRY_EXT: &str = ".pgsr";
const SCREEN_ENVELOPE_MAGIC: [u8; 4] = *b"PGSE";
const SCREEN_ENVELOPE_VERSION: u32 = 1;
const STALE_TMP_AGE: Duration = Duration::from_secs(3600);

pub(super) static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Configuration for explicit opt-in disk caching of compiled `CascadeLayers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CascadeCacheConfig {
    pub dir: PathBuf,
    /// SHA-256 hex digest of the exact loaded grammar input bytes.
    pub grammar_sha256: String,
    /// Maximum total bytes kept across cache entries in `dir` before LRU eviction.
    pub max_bytes: u64,
}

impl CascadeCacheConfig {
    /// Creates a cache configuration with `DEFAULT_CACHE_MAX_BYTES`.
    pub fn new(dir: PathBuf, grammar_sha256: String) -> Self {
        Self {
            dir,
            grammar_sha256,
            max_bytes: DEFAULT_CACHE_MAX_BYTES,
        }
    }

    /// Overrides the maximum total cache bytes retained in `dir`.
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }
}

/// Bounds `DecodeLimits` by `build_bytes` and `DecodeLimits::default().max_bytes` to prevent OOM.
pub(crate) fn decode_limits_for(build_bytes: u64) -> DecodeLimits {
    let ceiling = DecodeLimits::default().max_bytes;
    let max_bytes = usize::try_from(build_bytes)
        .unwrap_or(usize::MAX)
        .min(ceiling);
    DecodeLimits::bounded(max_bytes)
}

/// Computes the hex cache key over every parameter that affects the compiled `CascadeLayers`; `None` when the engine cannot be told from another.
pub(super) fn cache_key(
    grammar_sha256: &str,
    build_limits: (u64, u64),
    template_stage: Option<TemplateStage>,
) -> Option<String> {
    let engine = crate::engine_identity()?;
    Some(cache_key_with_parts(
        engine,
        CASCADE_CODEC_VERSION,
        grammar_sha256,
        build_limits,
        false,
        FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        template_stage,
    ))
}

#[allow(clippy::too_many_arguments)]
fn cache_key_with_parts(
    engine_build: &str,
    codec_version: u32,
    grammar_sha256: &str,
    build_limits: (u64, u64),
    supplied_roots: bool,
    foma_units: u64,
    op_caps: OpCaps,
    template_stage: Option<TemplateStage>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"pangloss-screen-cascade-cache/1\n");
    let update_str = |h: &mut Sha256, s: &str| {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    };
    update_str(&mut hasher, engine_build);
    hasher.update(codec_version.to_le_bytes());
    update_str(&mut hasher, grammar_sha256);
    hasher.update(build_limits.0.to_le_bytes());
    hasher.update(build_limits.1.to_le_bytes());
    hasher.update([u8::from(supplied_roots)]);
    hasher.update(foma_units.to_le_bytes());
    hasher.update(op_caps.op_units.to_le_bytes());
    hasher.update(op_caps.arcs.to_le_bytes());
    match template_stage {
        None => hasher.update([0]),
        Some(TemplateStage { required_slots }) => hasher.update([1, u8::from(required_slots)]),
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Computes the hex cache key for reduced screen tables (`.pgsr`), including `ReduceCaps` and `screen_max_bytes`.
pub(crate) fn screen_cache_key(
    grammar_sha256: &str,
    build_limits: (u64, u64),
    template_stage: Option<TemplateStage>,
    reduce_caps: ReduceCaps,
    screen_max_bytes: u64,
) -> Option<String> {
    let engine = crate::engine_identity()?;
    Some(screen_cache_key_with_parts(
        engine,
        CASCADE_CODEC_VERSION,
        SCREEN_CODEC_VERSION,
        grammar_sha256,
        build_limits,
        false,
        FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        template_stage,
        reduce_caps,
        screen_max_bytes,
    ))
}

const SCREEN_CACHE_DOMAIN: &[u8] = b"pangloss-screen-tables-cache/2\n";

#[cfg(test)]
pub(super) fn screen_cache_key_for_domain_and_version(
    domain: &[u8],
    grammar_sha256: &str,
    build_limits: (u64, u64),
    template_stage: Option<TemplateStage>,
    reduce_caps: ReduceCaps,
    screen_max_bytes: u64,
    screen_codec_version: u32,
) -> Option<String> {
    let engine = crate::engine_identity()?;
    Some(screen_cache_key_with_domain(
        domain,
        engine,
        CASCADE_CODEC_VERSION,
        screen_codec_version,
        grammar_sha256,
        build_limits,
        false,
        FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        template_stage,
        reduce_caps,
        screen_max_bytes,
    ))
}

#[allow(clippy::too_many_arguments)]
fn screen_cache_key_with_parts(
    engine_build: &str,
    cascade_codec_version: u32,
    screen_codec_version: u32,
    grammar_sha256: &str,
    build_limits: (u64, u64),
    supplied_roots: bool,
    foma_units: u64,
    op_caps: OpCaps,
    template_stage: Option<TemplateStage>,
    reduce_caps: ReduceCaps,
    screen_max_bytes: u64,
) -> String {
    screen_cache_key_with_domain(
        SCREEN_CACHE_DOMAIN,
        engine_build,
        cascade_codec_version,
        screen_codec_version,
        grammar_sha256,
        build_limits,
        supplied_roots,
        foma_units,
        op_caps,
        template_stage,
        reduce_caps,
        screen_max_bytes,
    )
}

#[allow(clippy::too_many_arguments)]
fn screen_cache_key_with_domain(
    domain: &[u8],
    engine_build: &str,
    cascade_codec_version: u32,
    screen_codec_version: u32,
    grammar_sha256: &str,
    build_limits: (u64, u64),
    supplied_roots: bool,
    foma_units: u64,
    op_caps: OpCaps,
    template_stage: Option<TemplateStage>,
    reduce_caps: ReduceCaps,
    screen_max_bytes: u64,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    let update_str = |h: &mut Sha256, s: &str| {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    };
    update_str(&mut hasher, engine_build);
    hasher.update(cascade_codec_version.to_le_bytes());
    hasher.update(screen_codec_version.to_le_bytes());
    update_str(&mut hasher, grammar_sha256);
    hasher.update(build_limits.0.to_le_bytes());
    hasher.update(build_limits.1.to_le_bytes());
    hasher.update([u8::from(supplied_roots)]);
    hasher.update(foma_units.to_le_bytes());
    hasher.update(op_caps.op_units.to_le_bytes());
    hasher.update(op_caps.arcs.to_le_bytes());
    match template_stage {
        None => hasher.update([0]),
        Some(TemplateStage { required_slots }) => hasher.update([1, u8::from(required_slots)]),
    }
    hasher.update((reduce_caps.max_states as u64).to_le_bytes());
    hasher.update((reduce_caps.max_arcs as u64).to_le_bytes());
    hasher.update(reduce_caps.max_pair_expansion.to_le_bytes());
    hasher.update(reduce_caps.max_work.to_le_bytes());
    hasher.update(reduce_caps.max_subset_work.to_le_bytes());
    hasher.update((reduce_caps.max_compose_states as u64).to_le_bytes());
    hasher.update((reduce_caps.max_compose_arcs as u64).to_le_bytes());
    hasher.update(reduce_caps.max_compose_work.to_le_bytes());
    hasher.update((reduce_caps.compose_keep_percent as u64).to_le_bytes());
    hasher.update((reduce_caps.compose_max_arcs_per_state as u64).to_le_bytes());
    hasher.update(screen_max_bytes.to_le_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
fn entry_path(dir: &Path, key: &str) -> PathBuf {
    entry_path_for(dir, key, ENTRY_EXT)
}

pub(super) fn entry_path_for(dir: &Path, key: &str, ext: &str) -> PathBuf {
    dir.join(format!("{key}{ext}"))
}

pub(super) fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_cache_entry_name(name: &str) -> bool {
    name.strip_suffix(ENTRY_EXT)
        .or_else(|| name.strip_suffix(SCREEN_ENTRY_EXT))
        .is_some_and(is_hex64)
        || super::cache_stats::is_stats_entry_name(name)
}

fn is_cache_tmp_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".tmp") else {
        return false;
    };
    stem.split_once('.').is_some_and(|(key, rest)| {
        is_hex64(key) && (rest.starts_with("pgcl.") || rest.starts_with("pgsr."))
    }) || super::cache_stats::is_stats_tmp_name(name)
}

pub(super) fn touch_mtime(path: &Path) {
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Bytes of the SHA-256 over the encoded layers that ends every entry.
const CHECKSUM_LEN: usize = 32;

/// What a lookup found: no readable entry, or one that fails its checksum or does not decode.
#[derive(Debug, PartialEq)]
pub(crate) enum Entry {
    Hit(CascadeLayers),
    Missing,
    Damaged,
}

/// Cached reduced screen tables paired with the character-to-token table needed for plain screening.
pub(crate) struct CachedScreen {
    pub(crate) screen: Box<Screen>,
    pub(crate) char_ids: Arc<BTreeMap<char, Token>>,
}

/// What a lookup of reduced screen tables found.
pub(crate) enum ScreenEntry {
    Hit(CachedScreen),
    Missing,
    Damaged,
}

fn encode_screen_envelope(screen: &Screen, char_ids: &BTreeMap<char, Token>) -> Option<Vec<u8>> {
    let table_bytes = screen.encode_tables()?;
    let count = u32::try_from(char_ids.len()).ok()?;
    let mut out = Vec::with_capacity(12 + char_ids.len() * 8 + table_bytes.len());
    out.extend_from_slice(&SCREEN_ENVELOPE_MAGIC);
    out.extend_from_slice(&SCREEN_ENVELOPE_VERSION.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for (&ch, &tok) in char_ids {
        out.extend_from_slice(&(ch as u32).to_le_bytes());
        out.extend_from_slice(&tok.to_le_bytes());
    }
    out.extend_from_slice(&table_bytes);
    Some(out)
}

fn decode_screen_envelope(
    payload: &[u8],
    decode_limits: DecodeLimits,
    caps: ScreenCaps,
) -> Option<CachedScreen> {
    if payload.len() > decode_limits.max_bytes || payload.len() < 12 {
        return None;
    }
    if payload[0..4] != SCREEN_ENVELOPE_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(payload[4..8].try_into().ok()?);
    if version != SCREEN_ENVELOPE_VERSION {
        return None;
    }
    let count = usize::try_from(u32::from_le_bytes(payload[8..12].try_into().ok()?)).ok()?;
    let entries_bytes = count.checked_mul(8)?;
    let pos = 12usize.checked_add(entries_bytes)?;
    if pos > payload.len() {
        return None;
    }
    let mut char_ids = BTreeMap::new();
    let mut prev: Option<char> = None;
    for i in 0..count {
        let base = 12 + i * 8;
        let ch_u32 = u32::from_le_bytes(payload[base..base + 4].try_into().ok()?);
        let tok = u32::from_le_bytes(payload[base + 4..base + 8].try_into().ok()?);
        let ch = char::from_u32(ch_u32)?;
        if prev.is_some_and(|p| p >= ch) {
            return None;
        }
        prev = Some(ch);
        char_ids.insert(ch, tok);
    }
    let screen = Screen::decode_tables(&payload[pos..], decode_limits, caps).ok()?;
    let universe = screen.universe();
    if char_ids.values().any(|&tok| (tok as usize) >= universe) {
        return None;
    }
    Some(CachedScreen {
        screen: Box::new(screen),
        char_ids: Arc::new(char_ids),
    })
}

fn split_verified(bytes: &[u8]) -> Option<&[u8]> {
    let (payload, checksum) = bytes.split_at_checked(bytes.len().checked_sub(CHECKSUM_LEN)?)?;
    (Sha256::digest(payload).as_slice() == checksum).then_some(payload)
}

fn read_verified_file(
    config: &CascadeCacheConfig,
    key: &str,
    ext: &str,
    limit: u64,
) -> Option<(PathBuf, Vec<u8>)> {
    let path = entry_path_for(&config.dir, key, ext);
    match fs::metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= limit => {}
        _ => return None,
    }
    let bytes = fs::read(&path).ok()?;
    Some((path, bytes))
}

/// Loads a cached entry, using it only when its checksum holds: a changed bit would otherwise change verdicts.
pub(crate) fn load_entry(
    config: &CascadeCacheConfig,
    key: &str,
    decode_limits: DecodeLimits,
) -> Entry {
    let limit = decode_limits.max_bytes as u64 + CHECKSUM_LEN as u64;
    let Some((path, bytes)) = read_verified_file(config, key, ENTRY_EXT, limit) else {
        return Entry::Missing;
    };
    let Some(payload) = split_verified(&bytes) else {
        return Entry::Damaged;
    };
    let Ok(layers) = CascadeLayers::decode_bytes(payload, decode_limits) else {
        return Entry::Damaged;
    };
    touch_mtime(&path);
    Entry::Hit(layers)
}

/// Loads cached reduced screen tables, using them only when the checksum and codec invariants hold.
pub(crate) fn load_screen_entry(
    config: &CascadeCacheConfig,
    key: &str,
    decode_limits: DecodeLimits,
    caps: ScreenCaps,
) -> ScreenEntry {
    let limit = decode_limits.max_bytes as u64 + CHECKSUM_LEN as u64;
    let Some((path, bytes)) = read_verified_file(config, key, SCREEN_ENTRY_EXT, limit) else {
        return ScreenEntry::Missing;
    };
    let Some(payload) = split_verified(&bytes) else {
        return ScreenEntry::Damaged;
    };
    let Some(cached) = decode_screen_envelope(payload, decode_limits, caps) else {
        return ScreenEntry::Damaged;
    };
    touch_mtime(&path);
    ScreenEntry::Hit(cached)
}

/// Atomically writes `layers` to `<dir>/<key>.pgcl` and runs bounded LRU eviction.
pub(crate) fn store_entry(config: &CascadeCacheConfig, key: &str, layers: &CascadeLayers) {
    write_atomic(config, key, ENTRY_EXT, layers.encode_bytes());
}

/// Atomically writes `screen`'s reduced tables and `char_ids` envelope to `<dir>/<key>.pgsr` and runs bounded LRU eviction.
pub(crate) fn store_screen_entry(
    config: &CascadeCacheConfig,
    key: &str,
    screen: &Screen,
    char_ids: &BTreeMap<char, Token>,
) {
    let Some(payload) = encode_screen_envelope(screen, char_ids) else {
        return;
    };
    write_atomic(config, key, SCREEN_ENTRY_EXT, payload);
}

fn write_atomic(config: &CascadeCacheConfig, key: &str, ext: &str, mut bytes: Vec<u8>) {
    if fs::create_dir_all(&config.dir).is_err() {
        return;
    }
    let marker = config.dir.join(ROOT_MARKER);
    if !marker.exists() {
        let _ = fs::write(&marker, b"");
    }
    sweep_stale_tmp(&config.dir);
    let checksum = Sha256::digest(&bytes);
    bytes.extend_from_slice(&checksum);
    if bytes.len() as u64 > config.max_bytes {
        return;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_path = config.dir.join(format!(
        "{key}{ext}.{}-{nanos}-{seq}.tmp",
        std::process::id()
    ));
    let write_ok = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(&bytes)?;
        file.flush()?;
        Ok(())
    })();
    if write_ok.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return;
    }
    let dest = entry_path_for(&config.dir, key, ext);
    if fs::rename(&tmp_path, &dest).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return;
    }
    evict_lru(&config.dir, &dest, config.max_bytes);
}

pub(super) fn sweep_stale_tmp(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_cache_tmp_name(name) {
            continue;
        }
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_TMP_AGE);
        if stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(super) fn evict_lru(dir: &Path, keep: &Path, max_bytes: u64) {
    let mut entries: Vec<(SystemTime, u64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|t| t.is_file())
                && entry.file_name().to_str().is_some_and(is_cache_entry_name)
        })
        .map(|entry| {
            let meta = entry.metadata().ok();
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            let len = meta.map_or(0, |m| m.len());
            (modified, len, entry.path())
        })
        .collect();
    let mut total: u64 = entries.iter().map(|(_, len, _)| *len).sum();
    if total <= max_bytes {
        return;
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    for (_, size, path) in entries {
        if total <= max_bytes {
            break;
        }
        if path != keep && fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_cascade::{identity_layer, BuildMeter};
    use pg_foma::cascade_intersect::build_cascade;
    use std::collections::BTreeMap;

    const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

    fn sample_layers() -> CascadeLayers {
        let g = pg_grammar::load(GRAMMAR).expect("fixture grammar loads");
        let mut meter = BuildMeter::default_limits();
        build_cascade(&g, false, &mut meter)
            .expect("fixture cascade builds")
            .0
    }

    fn minimal_layers(tag: char) -> CascadeLayers {
        let mut char_ids = BTreeMap::new();
        char_ids.insert(tag, 0);
        let mut meter = BuildMeter::default_limits();
        CascadeLayers {
            layers: vec![identity_layer(1, &mut meter).unwrap()],
            names: vec![format!("layer-{tag}")],
            phonology: Vec::new(),
            char_ids,
            supplied_roots: false,
        }
    }

    // Tests are dev builds, whose engine id is the same before and after any edit.
    #[cfg(debug_assertions)]
    #[test]
    fn a_dev_build_keys_the_cache_on_the_running_program() {
        assert_eq!(crate::BUILD_REVISION, "unknown");
        let grammar = "a".repeat(64);
        let keyed = |engine: &str| {
            cache_key_with_parts(
                engine,
                CASCADE_CODEC_VERSION,
                &grammar,
                (1, 2),
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        };
        let program = crate::program_sha256().unwrap();
        let key = cache_key(&grammar, (1, 2), None).unwrap();
        assert_ne!(key, keyed(crate::ENGINE_BUILD));
        assert_eq!(key, keyed(&format!("{}:{program}", crate::ENGINE_BUILD)));
    }

    #[test]
    fn cache_key_varies_with_every_build_affecting_parameter() {
        let limits = (4096 * 1024 * 1024, 2_000_000_000);
        let base = cache_key_with_parts(
            "pangloss/0.46.0+abc",
            CASCADE_CODEC_VERSION,
            "0".repeat(64).as_str(),
            limits,
            false,
            FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            None,
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+def",
                CASCADE_CODEC_VERSION,
                &"0".repeat(64),
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION + 1,
                &"0".repeat(64),
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                &"1".repeat(64),
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                &"0".repeat(64),
                (limits.0 - 1, limits.1),
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                &"0".repeat(64),
                (limits.0, limits.1 - 1),
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                &"0".repeat(64),
                limits,
                true,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                &"0".repeat(64),
                limits,
                false,
                FOMA_BUILD_UNITS + 1,
                OpCaps::SCREEN,
                None,
            )
        );
        assert_ne!(
            base,
            cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                &"0".repeat(64),
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::NONE,
                None,
            )
        );
        let staged_false = cache_key_with_parts(
            "pangloss/0.46.0+abc",
            CASCADE_CODEC_VERSION,
            &"0".repeat(64),
            limits,
            false,
            FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            Some(TemplateStage {
                required_slots: false,
            }),
        );
        let staged_true = cache_key_with_parts(
            "pangloss/0.46.0+abc",
            CASCADE_CODEC_VERSION,
            &"0".repeat(64),
            limits,
            false,
            FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            Some(TemplateStage {
                required_slots: true,
            }),
        );
        assert_ne!(base, staged_false);
        assert_ne!(base, staged_true);
        assert_ne!(staged_false, staged_true);
    }

    #[test]
    fn store_and_load_roundtrips_and_recovers_from_corrupt_entries() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let key = cache_key(&config.grammar_sha256, (1 << 30, 1_000_000), None).unwrap();
        let layers = sample_layers();

        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Missing
        );
        store_entry(&config, &key, &layers);
        assert!(dir.path().join(ROOT_MARKER).is_file());

        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Hit(layers.clone())
        );

        let path = entry_path(dir.path(), &key);
        let valid = fs::read(&path).unwrap();

        // Bad magic, wrong version, truncated, trailing bytes, and limit-exceeding all miss cleanly.
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        fs::write(&path, &bad_magic).unwrap();
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Damaged
        );

        let mut bad_version = valid.clone();
        bad_version[4..8].copy_from_slice(&(CASCADE_CODEC_VERSION + 99).to_le_bytes());
        fs::write(&path, &bad_version).unwrap();
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Damaged
        );

        fs::write(&path, &valid[..valid.len() / 2]).unwrap();
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Damaged
        );

        let mut trailing = valid.clone();
        trailing.push(0);
        fs::write(&path, &trailing).unwrap();
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Damaged
        );

        fs::write(&path, &valid).unwrap();
        assert_eq!(
            load_entry(
                &config,
                &key,
                DecodeLimits::bounded(valid.len() - CHECKSUM_LEN - 1)
            ),
            Entry::Missing
        );

        // Rebuild atomically overwrites the corrupt entry and restores cache hits.
        fs::write(&path, b"corrupt").unwrap();
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Damaged
        );
        store_entry(&config, &key, &layers);
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Hit(layers)
        );
    }

    #[test]
    fn no_single_bit_flip_of_an_entry_is_ever_used() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let key = cache_key(&config.grammar_sha256, (1 << 30, 1_000_000), None).unwrap();
        store_entry(&config, &key, &sample_layers());
        let path = entry_path(dir.path(), &key);
        let valid = fs::read(&path).unwrap();
        let mut used = Vec::new();
        for bit in 0..valid.len() * 8 {
            let mut flipped = valid.clone();
            flipped[bit / 8] ^= 1 << (bit % 8);
            fs::write(&path, &flipped).unwrap();
            if load_entry(&config, &key, DecodeLimits::default()) != Entry::Damaged {
                used.push((bit / 8, bit % 8));
            }
        }
        assert!(
            used.is_empty(),
            "{} of {} flips used: {used:?}",
            used.len(),
            valid.len() * 8
        );

        // An entry written before the checksum is the payload alone.
        fs::write(&path, &valid[..valid.len() - CHECKSUM_LEN]).unwrap();
        assert_eq!(
            load_entry(&config, &key, DecodeLimits::default()),
            Entry::Damaged
        );
    }

    #[test]
    fn bounded_lru_eviction_keeps_most_recently_used_and_ignores_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = minimal_layers('a');
        let b = minimal_layers('b');
        let c = minimal_layers('c');
        let one_size = (a.encode_bytes().len() + CHECKSUM_LEN) as u64;
        assert_eq!(a.encode_bytes().len(), b.encode_bytes().len());
        assert_eq!(a.encode_bytes().len(), c.encode_bytes().len());

        let ka = "a".repeat(64);
        let kb = "b".repeat(64);
        let kc = "c".repeat(64);
        // Room for two entries, not three.
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "0".repeat(64))
            .with_max_bytes(one_size * 2 + 10);

        let foreign_file = dir.path().join("unrelated.txt");
        let foreign_dir = dir.path().join("subdir");
        fs::write(&foreign_file, vec![b'z'; (one_size as usize) * 10]).unwrap();
        fs::create_dir_all(&foreign_dir).unwrap();
        fs::write(foreign_dir.join("keep.bin"), b"keep").unwrap();

        store_entry(&config, &ka, &a);
        std::thread::sleep(Duration::from_millis(20));
        store_entry(&config, &kb, &b);
        std::thread::sleep(Duration::from_millis(20));

        // Hit `ka` so `kb` becomes the least recently used entry.
        assert_eq!(
            load_entry(&config, &ka, DecodeLimits::default()),
            Entry::Hit(a)
        );
        std::thread::sleep(Duration::from_millis(20));

        store_entry(&config, &kc, &c);

        assert!(entry_path(dir.path(), &ka).is_file(), "hit entry kept");
        assert!(!entry_path(dir.path(), &kb).exists(), "LRU entry evicted");
        assert!(entry_path(dir.path(), &kc).is_file(), "new entry kept");
        assert!(foreign_file.is_file(), "foreign file untouched");
        assert!(
            foreign_dir.join("keep.bin").is_file(),
            "foreign dir untouched"
        );
    }

    #[test]
    fn sweep_removes_only_old_cache_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let old_tmp = dir
            .path()
            .join(format!("{}.pgcl.1-2-0.tmp", "a".repeat(64)));
        let fresh_tmp = dir
            .path()
            .join(format!("{}.pgcl.1-2-1.tmp", "b".repeat(64)));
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
        assert!(!old_tmp.exists(), "stale cache tmp swept");
        assert!(fresh_tmp.is_file(), "fresh cache tmp kept");
        assert!(foreign_tmp.is_file(), "unrelated tmp kept");
    }

    #[test]
    fn screen_cache_key_varies_with_every_reduce_cap_and_screen_param() {
        let limits = (4096 * 1024 * 1024, 2_000_000_000);
        let rc = ReduceCaps::default();
        let g = "0".repeat(64);
        let base = screen_cache_key_with_parts(
            "pangloss/0.46.0+abc",
            CASCADE_CODEC_VERSION,
            SCREEN_CODEC_VERSION,
            &g,
            limits,
            false,
            FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
            None,
            rc,
            ScreenCaps::default().max_bytes,
        );
        let with_rc = |r: ReduceCaps| {
            screen_cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                SCREEN_CODEC_VERSION,
                &g,
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
                r,
                ScreenCaps::default().max_bytes,
            )
        };
        assert_ne!(
            base,
            screen_cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                SCREEN_CODEC_VERSION + 1,
                &g,
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
                rc,
                ScreenCaps::default().max_bytes,
            )
        );
        assert_ne!(
            base,
            screen_cache_key_with_parts(
                "pangloss/0.46.0+abc",
                CASCADE_CODEC_VERSION,
                SCREEN_CODEC_VERSION,
                &g,
                limits,
                false,
                FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                None,
                rc,
                ScreenCaps::default().max_bytes - 1,
            )
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_states: rc.max_states + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_arcs: rc.max_arcs + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_pair_expansion: rc.max_pair_expansion + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_work: rc.max_work + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_subset_work: rc.max_subset_work + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_compose_states: rc.max_compose_states + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_compose_arcs: rc.max_compose_arcs + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                max_compose_work: rc.max_compose_work + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                compose_keep_percent: rc.compose_keep_percent + 1,
                ..rc
            })
        );
        assert_ne!(
            base,
            with_rc(ReduceCaps {
                compose_max_arcs_per_state: rc.compose_max_arcs_per_state + 1,
                ..rc
            })
        );
    }

    #[test]
    fn screen_entry_roundtrips_detects_corruption_and_sweeps_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let key = screen_cache_key(
            &config.grammar_sha256,
            (1 << 30, 1_000_000),
            None,
            ReduceCaps::default(),
            ScreenCaps::default().max_bytes,
        )
        .unwrap();
        let layers = sample_layers();
        let reduced = layers.screen_layers(ReduceCaps::default());
        let screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        assert_eq!(screen.refusal(), None);

        assert!(matches!(
            load_screen_entry(
                &config,
                &key,
                DecodeLimits::default(),
                ScreenCaps::default()
            ),
            ScreenEntry::Missing
        ));
        store_screen_entry(&config, &key, &screen, &layers.char_ids);
        let dest = entry_path_for(dir.path(), &key, SCREEN_ENTRY_EXT);
        assert!(dest.is_file());
        match load_screen_entry(
            &config,
            &key,
            DecodeLimits::default(),
            ScreenCaps::default(),
        ) {
            ScreenEntry::Hit(cached) => assert_eq!(*cached.char_ids, layers.char_ids),
            _ => panic!("expected Hit"),
        }

        let mut bytes = fs::read(&dest).unwrap();
        bytes[10] ^= 1;
        fs::write(&dest, &bytes).unwrap();
        assert!(matches!(
            load_screen_entry(
                &config,
                &key,
                DecodeLimits::default(),
                ScreenCaps::default()
            ),
            ScreenEntry::Damaged
        ));

        let old_tmp = dir
            .path()
            .join(format!("{}.pgsr.1-2-0.tmp", "c".repeat(64)));
        fs::write(&old_tmp, b"tmp").unwrap();
        let two_hours_ago = SystemTime::now() - Duration::from_secs(7200);
        OpenOptions::new()
            .write(true)
            .open(&old_tmp)
            .unwrap()
            .set_modified(two_hours_ago)
            .unwrap();
        sweep_stale_tmp(dir.path());
        assert!(!old_tmp.exists(), "stale pgsr tmp swept");
    }

    #[test]
    fn no_single_bit_flip_of_a_screen_entry_is_ever_used() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let key = screen_cache_key(
            &config.grammar_sha256,
            (1 << 30, 1_000_000),
            None,
            ReduceCaps::default(),
            ScreenCaps::default().max_bytes,
        )
        .unwrap();
        let layers = sample_layers();
        let reduced = layers.screen_layers(ReduceCaps::default());
        let screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        assert_eq!(screen.refusal(), None);
        store_screen_entry(&config, &key, &screen, &layers.char_ids);
        let path = entry_path_for(dir.path(), &key, SCREEN_ENTRY_EXT);
        let valid = fs::read(&path).unwrap();
        let mut used = Vec::new();
        for bit in 0..valid.len() * 8 {
            let mut flipped = valid.clone();
            flipped[bit / 8] ^= 1 << (bit % 8);
            fs::write(&path, &flipped).unwrap();
            if !matches!(
                load_screen_entry(
                    &config,
                    &key,
                    DecodeLimits::default(),
                    ScreenCaps::default()
                ),
                ScreenEntry::Damaged
            ) {
                used.push((bit / 8, bit % 8));
            }
        }
        assert!(
            used.is_empty(),
            "{} of {} flips used: {used:?}",
            used.len(),
            valid.len() * 8
        );

        fs::write(&path, &valid[..valid.len() - CHECKSUM_LEN]).unwrap();
        assert!(matches!(
            load_screen_entry(
                &config,
                &key,
                DecodeLimits::default(),
                ScreenCaps::default()
            ),
            ScreenEntry::Damaged
        ));
    }

    #[test]
    fn screen_envelope_rejects_bad_magic_version_unsorted_chars_and_oob_token() {
        let dir = tempfile::tempdir().unwrap();
        let config = CascadeCacheConfig::new(dir.path().to_path_buf(), "a".repeat(64));
        let key = screen_cache_key(
            &config.grammar_sha256,
            (1 << 30, 1_000_000),
            None,
            ReduceCaps::default(),
            ScreenCaps::default().max_bytes,
        )
        .unwrap();
        let layers = sample_layers();
        let reduced = layers.screen_layers(ReduceCaps::default());
        let screen = Screen::new(&reduced.refs(), ScreenCaps::default());
        let table_bytes = screen.encode_tables().unwrap();
        let path = entry_path_for(dir.path(), &key, SCREEN_ENTRY_EXT);
        let check_damaged = |payload: Vec<u8>| {
            write_atomic(&config, &key, SCREEN_ENTRY_EXT, payload);
            assert!(matches!(
                load_screen_entry(
                    &config,
                    &key,
                    DecodeLimits::default(),
                    ScreenCaps::default()
                ),
                ScreenEntry::Damaged
            ));
        };
        let make = |magic: [u8; 4], version: u32, pairs: &[(u32, u32)]| {
            let mut out = Vec::new();
            out.extend_from_slice(&magic);
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
            for &(ch, tok) in pairs {
                out.extend_from_slice(&ch.to_le_bytes());
                out.extend_from_slice(&tok.to_le_bytes());
            }
            out.extend_from_slice(&table_bytes);
            out
        };

        check_damaged(make(*b"PGSR", 1, &[]));
        check_damaged(make(SCREEN_ENVELOPE_MAGIC, 2, &[]));
        check_damaged(make(
            SCREEN_ENVELOPE_MAGIC,
            1,
            &[(b'b' as u32, 0), (b'a' as u32, 0)],
        ));
        check_damaged(make(
            SCREEN_ENVELOPE_MAGIC,
            1,
            &[(b'a' as u32, 0), (b'a' as u32, 0)],
        ));
        check_damaged(make(SCREEN_ENVELOPE_MAGIC, 1, &[(0xD800, 0)]));
        check_damaged(make(
            SCREEN_ENVELOPE_MAGIC,
            1,
            &[(b'a' as u32, screen.universe() as u32)],
        ));
        assert!(path.is_file());
    }
}
