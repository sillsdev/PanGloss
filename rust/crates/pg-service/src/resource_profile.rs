//! Unified memory-vs-CPU resource presets across parser, cascade screen, and live document stats (#962).

use std::fmt;
use std::str::FromStr;

use pg_parse::EngineConfig;
use serde::{Deserialize, Serialize};

use crate::morpheme_stats::DocumentStatsLimits;
use crate::second_chance_cache::CacheLimits;

const MIB: usize = 1024 * 1024;
const CASCADE_MIB: u64 = 1 << 20;

/// Host target whose base [`EngineConfig`] (`work_cap`, `generation_cap`) a [`ResourceProfile`] tunes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EngineTarget {
    /// CLI and `pangloss serve`.
    #[default]
    Cli,
    /// Native C ABI (`pg-ffi`).
    NativeAbi,
    /// Browser WebAssembly (`pg-wasm`).
    Browser,
}

impl EngineTarget {
    /// Base [`EngineConfig`] for this host target before profile tuning.
    pub const fn base_config(self) -> EngineConfig {
        match self {
            Self::Cli => EngineConfig::cli(),
            Self::NativeAbi => EngineConfig::native_abi(),
            Self::Browser => EngineConfig::browser(),
        }
    }
}

/// Named resource preset balancing memory footprint against CPU throughput across parser, cascade screen, and live document stats.
///
/// | Profile | `word_mem_cap` | `capture_cap` | Cascade `BuildLimits::bytes` | `DocumentStatsLimits` (native / `wasm32`, `max_docs`) | Verdict cache (entries / bytes) | Suggest cache (entries / bytes) | Predict cache (entries / bytes) | Templates cache (entries / bytes) | Trace details cache (entries / bytes) |
/// |---|---|---|---|---|---|---|---|---|---|
/// | `low-memory` | 32 MiB | 64 MiB | 512 MiB | 2 MiB / 1 MiB, 4 | 32,768 / 8 MiB | 4,096 / 4 MiB | 1,024 / 2 MiB | 8 / 4 MiB | 64 / 2 MiB |
/// | `balanced` (default) | 100 MiB | 256 MiB | 4096 MiB (4 GiB) | 8 MiB / 4 MiB, 8 | 131,072 / 32 MiB | 16,384 / 16 MiB | 4,096 / 8 MiB | 32 / 16 MiB | 256 / 8 MiB |
/// | `throughput` | 256 MiB | 512 MiB | 8192 MiB (8 GiB) | 32 MiB / 8 MiB, 16 | 262,144 / 64 MiB | 65,536 / 64 MiB | 16,384 / 32 MiB | 64 / 32 MiB | 512 / 32 MiB |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ResourceProfile {
    /// Conservative memory footprint for memory-constrained hosts.
    LowMemory,
    /// Existing defaults across parser, cascade screen, and live document stats.
    #[default]
    Balanced,
    /// Generous memory caps to avoid pruning or cache eviction under heavy workloads.
    Throughput,
}

impl ResourceProfile {
    /// All profiles in monotonic order (`low-memory`, `balanced`, `throughput`).
    pub const ALL: [Self; 3] = [Self::LowMemory, Self::Balanced, Self::Throughput];

    /// Kebab-case wire and CLI name of this profile.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LowMemory => "low-memory",
            Self::Balanced => "balanced",
            Self::Throughput => "throughput",
        }
    }

    /// Parser memory and capture bounds for `self` applied on top of `target`'s base [`EngineConfig`].
    ///
    /// [`ResourceProfile::Balanced`] returns `target.base_config()` unchanged.
    pub const fn engine_config(&self, target: EngineTarget) -> EngineConfig {
        let base = target.base_config();
        match self {
            Self::LowMemory => base
                .with_word_mem_cap(Some(32 * MIB))
                .with_capture_cap(Some(64 * MIB)),
            Self::Balanced => base,
            Self::Throughput => base
                .with_word_mem_cap(Some(256 * MIB))
                .with_capture_cap(Some(512 * MIB)),
        }
    }

    /// Cascade screen build byte ceiling for `self`.
    ///
    /// [`ResourceProfile::Balanced`] returns `4096 MiB` (`4 GiB`).
    pub const fn screen_build_bytes(&self) -> u64 {
        match self {
            Self::LowMemory => 512 * CASCADE_MIB,
            Self::Balanced => 4096 * CASCADE_MIB,
            Self::Throughput => 8192 * CASCADE_MIB,
        }
    }

    /// Distinct table byte budget per `QuerySet` batch during `screen --query`.
    ///
    /// [`ResourceProfile::Balanced`] matches `pg_cascade::query_engine::SET_TABLE_BYTES` (`256 MiB`).
    pub const fn screen_query_table_bytes(&self) -> usize {
        match self {
            Self::LowMemory => 128 * MIB,
            Self::Balanced => 256 * MIB,
            Self::Throughput => 1024 * MIB,
        }
    }

    /// Cascade screen [`BuildLimits`](crate::screen::BuildLimits) for `self`.
    ///
    /// [`ResourceProfile::Balanced`] equals [`BuildLimits::default`](crate::screen::BuildLimits::default).
    pub fn build_limits(&self) -> crate::screen::BuildLimits {
        match self {
            Self::Balanced => crate::screen::BuildLimits::default(),
            Self::LowMemory | Self::Throughput => crate::screen::BuildLimits {
                bytes: self.screen_build_bytes(),
                ..crate::screen::BuildLimits::default()
            },
        }
    }

    /// Live `documentStats` caps for `self`.
    ///
    /// [`ResourceProfile::Balanced`] equals [`DocumentStatsLimits::default`].
    pub const fn document_stats_limits(&self) -> DocumentStatsLimits {
        #[cfg(target_arch = "wasm32")]
        const LOW_BYTES: usize = MIB;
        #[cfg(not(target_arch = "wasm32"))]
        const LOW_BYTES: usize = 2 * MIB;

        #[cfg(target_arch = "wasm32")]
        const THROUGHPUT_BYTES: usize = 8 * MIB;
        #[cfg(not(target_arch = "wasm32"))]
        const THROUGHPUT_BYTES: usize = 32 * MIB;

        match self {
            Self::LowMemory => DocumentStatsLimits::new(LOW_BYTES, 4),
            Self::Balanced => DocumentStatsLimits::new(
                DocumentStatsLimits::DEFAULT_MAX_BYTES,
                DocumentStatsLimits::DEFAULT_MAX_DOCS,
            ),
            Self::Throughput => DocumentStatsLimits::new(THROUGHPUT_BYTES, 16),
        }
    }

    /// Verdict cache entry and byte caps for `self`.
    ///
    /// [`ResourceProfile::Balanced`] matches `verdict_cache` defaults.
    pub const fn verdict_cache_limits(&self) -> CacheLimits {
        match self {
            Self::LowMemory => CacheLimits::new(32_768, 8 * MIB),
            Self::Balanced => CacheLimits::new(
                crate::verdict_cache::MAX_ENTRIES,
                crate::verdict_cache::MAX_BYTES,
            ),
            Self::Throughput => CacheLimits::new(262_144, 64 * MIB),
        }
    }

    /// Suggest answer cache entry and byte caps for `self`.
    ///
    /// [`ResourceProfile::Balanced`] matches `suggest_cache` defaults.
    pub const fn suggest_cache_limits(&self) -> CacheLimits {
        match self {
            Self::LowMemory => CacheLimits::new(4_096, 4 * MIB),
            Self::Balanced => CacheLimits::new(
                crate::suggest_cache::MAX_ENTRIES,
                crate::suggest_cache::MAX_BYTES,
            ),
            Self::Throughput => CacheLimits::new(65_536, 64 * MIB),
        }
    }

    /// Predict answer cache entry and byte caps for `self`.
    ///
    /// [`ResourceProfile::Balanced`] matches `predict_cache` defaults.
    pub const fn predict_cache_limits(&self) -> CacheLimits {
        match self {
            Self::LowMemory => CacheLimits::new(1_024, 2 * MIB),
            Self::Balanced => CacheLimits::new(
                crate::predict_cache::MAX_ENTRIES,
                crate::predict_cache::MAX_BYTES,
            ),
            Self::Throughput => CacheLimits::new(16_384, 32 * MIB),
        }
    }

    /// Templates answer cache entry and byte caps for `self`.
    ///
    /// [`ResourceProfile::Balanced`] matches `response_cache` defaults.
    pub const fn templates_cache_limits(&self) -> CacheLimits {
        match self {
            Self::LowMemory => CacheLimits::new(8, 4 * MIB),
            Self::Balanced => CacheLimits::new(
                crate::response_cache::TEMPLATES_MAX_ENTRIES,
                crate::response_cache::TEMPLATES_MAX_BYTES,
            ),
            Self::Throughput => CacheLimits::new(64, 32 * MIB),
        }
    }

    /// Trace-details answer cache entry and byte caps for `self`.
    ///
    /// [`ResourceProfile::Balanced`] matches `response_cache` defaults.
    pub const fn trace_details_cache_limits(&self) -> CacheLimits {
        match self {
            Self::LowMemory => CacheLimits::new(64, 2 * MIB),
            Self::Balanced => CacheLimits::new(
                crate::response_cache::TRACE_DETAILS_MAX_ENTRIES,
                crate::response_cache::TRACE_DETAILS_MAX_BYTES,
            ),
            Self::Throughput => CacheLimits::new(512, 32 * MIB),
        }
    }

    /// Untrusted `.pgpack` container and decompression limits for `self`.
    pub const fn untrusted_pack_limits(self) -> pg_pack::PackLimits {
        match self {
            Self::LowMemory => pg_pack::PackLimits::untrusted_wasm(),
            Self::Balanced | Self::Throughput => pg_pack::PackLimits::untrusted_native(),
        }
    }
}

impl fmt::Display for ResourceProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ResourceProfile {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "low-memory" => Ok(Self::LowMemory),
            "balanced" => Ok(Self::Balanced),
            "throughput" => Ok(Self::Throughput),
            _ => Err(format!(
                "invalid resource profile {s:?}; expected one of low-memory, balanced, throughput"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_matches_existing_defaults() {
        let profile = ResourceProfile::default();
        assert_eq!(profile, ResourceProfile::Balanced);
        assert_eq!(
            profile.engine_config(EngineTarget::Cli),
            EngineConfig::cli()
        );
        assert_eq!(
            profile.engine_config(EngineTarget::NativeAbi),
            EngineConfig::native_abi()
        );
        assert_eq!(
            profile.engine_config(EngineTarget::Browser),
            EngineConfig::browser()
        );
        assert_eq!(
            profile
                .engine_config(EngineTarget::Cli)
                .identity_overrides(),
            None
        );
        assert_eq!(
            profile.document_stats_limits(),
            DocumentStatsLimits::default()
        );
        assert_eq!(
            profile.verdict_cache_limits(),
            CacheLimits::new(
                crate::verdict_cache::MAX_ENTRIES,
                crate::verdict_cache::MAX_BYTES
            )
        );
        assert_eq!(
            profile.suggest_cache_limits(),
            CacheLimits::new(
                crate::suggest_cache::MAX_ENTRIES,
                crate::suggest_cache::MAX_BYTES
            )
        );
        assert_eq!(
            profile.predict_cache_limits(),
            CacheLimits::new(
                crate::predict_cache::MAX_ENTRIES,
                crate::predict_cache::MAX_BYTES
            )
        );
        assert_eq!(
            profile.templates_cache_limits(),
            CacheLimits::new(
                crate::response_cache::TEMPLATES_MAX_ENTRIES,
                crate::response_cache::TEMPLATES_MAX_BYTES
            )
        );
        assert_eq!(
            profile.trace_details_cache_limits(),
            CacheLimits::new(
                crate::response_cache::TRACE_DETAILS_MAX_ENTRIES,
                crate::response_cache::TRACE_DETAILS_MAX_BYTES
            )
        );
        assert_eq!(profile.screen_build_bytes(), 4096 * CASCADE_MIB);
        assert_eq!(profile.screen_query_table_bytes(), 256 * MIB);
        assert_eq!(
            profile.screen_query_table_bytes() as u64,
            pg_cascade::query_engine::SET_TABLE_BYTES
        );
        assert_eq!(
            profile.build_limits().bytes,
            crate::screen::BuildLimits::default().bytes
        );
    }

    #[test]
    fn profiles_are_monotonic_across_memory_and_doc_caps() {
        let low = ResourceProfile::LowMemory;
        let bal = ResourceProfile::Balanced;
        let hi = ResourceProfile::Throughput;

        for target in [
            EngineTarget::Cli,
            EngineTarget::NativeAbi,
            EngineTarget::Browser,
        ] {
            let cfg_low = low.engine_config(target);
            let cfg_bal = bal.engine_config(target);
            let cfg_hi = hi.engine_config(target);
            assert!(cfg_low.word_mem_cap <= cfg_bal.word_mem_cap);
            assert!(cfg_bal.word_mem_cap <= cfg_hi.word_mem_cap);
            assert!(cfg_low.capture_cap <= cfg_bal.capture_cap);
            assert!(cfg_bal.capture_cap <= cfg_hi.capture_cap);
            assert_eq!(cfg_low.work_cap, cfg_bal.work_cap);
            assert_eq!(cfg_bal.work_cap, cfg_hi.work_cap);
            assert_eq!(cfg_low.generation_cap, cfg_bal.generation_cap);
            assert_eq!(cfg_bal.generation_cap, cfg_hi.generation_cap);
        }

        assert!(low.screen_build_bytes() <= bal.screen_build_bytes());
        assert!(bal.screen_build_bytes() <= hi.screen_build_bytes());
        assert!(low.screen_query_table_bytes() <= bal.screen_query_table_bytes());
        assert!(bal.screen_query_table_bytes() <= hi.screen_query_table_bytes());

        {
            assert!(low.build_limits().bytes <= bal.build_limits().bytes);
            assert!(bal.build_limits().bytes <= hi.build_limits().bytes);
        }

        let docs_low = low.document_stats_limits();
        let docs_bal = bal.document_stats_limits();
        let docs_hi = hi.document_stats_limits();
        assert!(docs_low.max_bytes <= docs_bal.max_bytes);
        assert!(docs_bal.max_bytes <= docs_hi.max_bytes);
        assert!(docs_low.max_docs <= docs_bal.max_docs);
        assert!(docs_bal.max_docs <= docs_hi.max_docs);

        let v_low = low.verdict_cache_limits();
        let v_bal = bal.verdict_cache_limits();
        let v_hi = hi.verdict_cache_limits();
        assert!(v_low.max_entries <= v_bal.max_entries && v_bal.max_entries <= v_hi.max_entries);
        assert!(v_low.max_bytes <= v_bal.max_bytes && v_bal.max_bytes <= v_hi.max_bytes);

        let s_low = low.suggest_cache_limits();
        let s_bal = bal.suggest_cache_limits();
        let s_hi = hi.suggest_cache_limits();
        assert!(s_low.max_entries <= s_bal.max_entries && s_bal.max_entries <= s_hi.max_entries);
        assert!(s_low.max_bytes <= s_bal.max_bytes && s_bal.max_bytes <= s_hi.max_bytes);

        let p_low = low.predict_cache_limits();
        let p_bal = bal.predict_cache_limits();
        let p_hi = hi.predict_cache_limits();
        assert!(p_low.max_entries <= p_bal.max_entries && p_bal.max_entries <= p_hi.max_entries);
        assert!(p_low.max_bytes <= p_bal.max_bytes && p_bal.max_bytes <= p_hi.max_bytes);

        let t_low = low.templates_cache_limits();
        let t_bal = bal.templates_cache_limits();
        let t_hi = hi.templates_cache_limits();
        assert!(t_low.max_entries <= t_bal.max_entries && t_bal.max_entries <= t_hi.max_entries);
        assert!(t_low.max_bytes <= t_bal.max_bytes && t_bal.max_bytes <= t_hi.max_bytes);

        let td_low = low.trace_details_cache_limits();
        let td_bal = bal.trace_details_cache_limits();
        let td_hi = hi.trace_details_cache_limits();
        assert!(
            td_low.max_entries <= td_bal.max_entries && td_bal.max_entries <= td_hi.max_entries
        );
        assert!(td_low.max_bytes <= td_bal.max_bytes && td_bal.max_bytes <= td_hi.max_bytes);

        let pack_low = low.untrusted_pack_limits();
        let pack_bal = bal.untrusted_pack_limits();
        let pack_hi = hi.untrusted_pack_limits();
        assert_eq!(pack_low, pg_pack::PackLimits::untrusted_wasm());
        assert_eq!(pack_bal, pg_pack::PackLimits::untrusted_native());
        assert_eq!(pack_hi, pg_pack::PackLimits::untrusted_native());
        assert!(pack_low.version.max_total_bytes <= 64 * 1024 * 1024);
        assert!(pack_low.version.max_total_bytes <= pack_bal.version.max_total_bytes);
        assert!(pack_bal.version.max_total_bytes <= pack_hi.version.max_total_bytes);
    }

    #[test]
    fn roundtrips_string_and_json_and_rejects_unknown() {
        for (profile, name) in [
            (ResourceProfile::LowMemory, "low-memory"),
            (ResourceProfile::Balanced, "balanced"),
            (ResourceProfile::Throughput, "throughput"),
        ] {
            assert_eq!(profile.to_string(), name);
            assert_eq!(name.parse::<ResourceProfile>().unwrap(), profile);
            let json = serde_json::to_string(&profile).unwrap();
            assert_eq!(json, format!("{name:?}"));
            let back: ResourceProfile = serde_json::from_str(&json).unwrap();
            assert_eq!(back, profile);
        }
        assert!("invalid".parse::<ResourceProfile>().is_err());
        assert!("Balanced".parse::<ResourceProfile>().is_err());
    }

    #[cfg(feature = "schema")]
    #[test]
    fn schema_lists_kebab_case_variants() {
        let schema = schemars::generate::SchemaSettings::draft07()
            .into_generator()
            .into_root_schema_for::<ResourceProfile>();
        let value = serde_json::to_value(schema).unwrap();
        let names: Vec<String> =
            if let Some(variants) = value.get("enum").and_then(|v| v.as_array()) {
                variants
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            } else {
                value["oneOf"]
                    .as_array()
                    .expect("oneOf enum variants")
                    .iter()
                    .filter_map(|v| v["const"].as_str().map(str::to_string))
                    .collect()
            };
        assert_eq!(names, ["low-memory", "balanced", "throughput"]);
    }
}
