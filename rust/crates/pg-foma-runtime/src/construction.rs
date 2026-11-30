//! Construction choices within TunedSurfaceProbed and the evidence for each attempt.
use serde::{Deserialize, Serialize};

pub const DEFAULT_CLOSURE_DEPTH: usize = 64;
pub const DEFAULT_COMPOUND_DEPTH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConstructionStrategy {
    SurfaceEnum,
    Factored,
}

impl ConstructionStrategy {
    pub const ALL: [Self; 2] = [Self::SurfaceEnum, Self::Factored];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SurfaceEnum => "surface-enum",
            Self::Factored => "factored",
        }
    }
}

impl std::str::FromStr for ConstructionStrategy {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "surface-enum" => Ok(Self::SurfaceEnum),
            "factored" => Ok(Self::Factored),
            _ => Err(format!("unknown FST construction strategy {value:?}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StrategySelection {
    SurfaceEnum,
    Factored,
    Auto,
}

impl std::str::FromStr for StrategySelection {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "surface-enum" => Ok(Self::SurfaceEnum),
            "factored" => Ok(Self::Factored),
            "auto" => Ok(Self::Auto),
            _ => Err(format!(
                "unknown FST strategy {value:?}; use surface-enum, factored or auto"
            )),
        }
    }
}

/// Containment limits, independent of the grammar's per-rule application bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StructuralClosureLimits {
    pub work_limit: usize,
    pub retained_bytes_limit: usize,
}

impl Default for StructuralClosureLimits {
    fn default() -> Self {
        Self {
            work_limit: 100_000,
            retained_bytes_limit: 16 * 1024 * 1024,
        }
    }
}

impl StructuralClosureLimits {
    pub fn from_env() -> Result<Self, String> {
        Self::from_overrides(None, None)
    }

    /// Explicit per-build values take precedence over the existing environment settings.
    pub fn from_overrides(work: Option<usize>, bytes: Option<usize>) -> Result<Self, String> {
        Self::resolve(work, bytes, |name| std::env::var(name))
    }

    fn resolve(
        work: Option<usize>,
        bytes: Option<usize>,
        mut lookup: impl FnMut(&str) -> Result<String, std::env::VarError>,
    ) -> Result<Self, String> {
        let mut limit = |explicit: Option<usize>, name: &str, default: usize| {
            if let Some(value) = explicit {
                return Ok(value);
            }
            match lookup(name) {
                Ok(value) => value
                    .parse()
                    .map_err(|_| format!("{name} must be a nonnegative integer; got {value:?}")),
                Err(std::env::VarError::NotPresent) => Ok(default),
                Err(error) => Err(format!("cannot read {name}: {error}")),
            }
        };
        let defaults = Self::default();
        Ok(Self {
            work_limit: limit(
                work,
                "HC_STRUCTURAL_CLOSURE_WORK_LIMIT",
                defaults.work_limit,
            )?,
            retained_bytes_limit: limit(
                bytes,
                "HC_STRUCTURAL_CLOSURE_BYTES_LIMIT",
                defaults.retained_bytes_limit,
            )?,
        })
    }
}

/// Operational limits, independent of the grammar's authored language bounds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConstructionBounds {
    /// Optional additional logical-work cap. None preserves the surface constructor
    /// without imposing the characterization probe's separate 3,000-step budget.
    pub closure_work: Option<usize>,
    /// None resolves HC_STRUCTURAL_CLOSURE_WORK_LIMIT (default 100,000 syntheses).
    #[serde(default)]
    pub structural_work: Option<usize>,
    /// None resolves HC_STRUCTURAL_CLOSURE_BYTES_LIMIT (default 16 MiB retained charge).
    #[serde(default)]
    pub structural_bytes: Option<usize>,
    /// None uses HC_COMPOSE_CHAIN_DEPTH_BUDGET, then the default closure depth.
    #[serde(default)]
    pub closure_depth: Option<usize>,
    /// None uses HC_COMPOUND_CHAIN_DEPTH_BUDGET, then the compose cap, then 200.
    #[serde(default)]
    pub compound_depth: Option<usize>,
    /// None resolves the legacy HC_DERIV_CHAIN_DEPTH_BUDGET setting once per build.
    pub derivation_depth: Option<usize>,
}

impl ConstructionBounds {
    /// Resolve once per build; explicit request values override the existing environment controls.
    pub fn resolve_depths_from_env(&mut self) {
        let general = if self.closure_depth.is_none() || self.compound_depth.is_none() {
            crate::compose_budget::chain_depth_cap_from_env()
        } else {
            None
        };
        self.closure_depth = Some(
            self.closure_depth
                .or(general)
                .unwrap_or(DEFAULT_CLOSURE_DEPTH),
        );
        self.compound_depth = Some(self.compound_depth.unwrap_or_else(|| {
            std::env::var("HC_COMPOUND_CHAIN_DEPTH_BUDGET")
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .map(crate::compose_budget::clamp_chain_depth_cap)
                .or(general)
                .unwrap_or(DEFAULT_COMPOUND_DEPTH)
        }));
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FstCompileConfig {
    pub strategy: StrategySelection,
    pub auto_order: Vec<ConstructionStrategy>,
    pub bounds: ConstructionBounds,
}

impl Default for FstCompileConfig {
    fn default() -> Self {
        Self {
            strategy: StrategySelection::SurfaceEnum,
            auto_order: ConstructionStrategy::ALL.to_vec(),
            bounds: ConstructionBounds::default(),
        }
    }
}

impl FstCompileConfig {
    pub fn for_strategy(strategy: ConstructionStrategy) -> Self {
        Self {
            strategy: match strategy {
                ConstructionStrategy::SurfaceEnum => StrategySelection::SurfaceEnum,
                ConstructionStrategy::Factored => StrategySelection::Factored,
            },
            ..Self::default()
        }
    }

    pub fn strategies(&self) -> Result<Vec<ConstructionStrategy>, String> {
        match self.strategy {
            StrategySelection::SurfaceEnum => Ok(vec![ConstructionStrategy::SurfaceEnum]),
            StrategySelection::Factored => Ok(vec![ConstructionStrategy::Factored]),
            StrategySelection::Auto => {
                if self.auto_order.is_empty() {
                    return Err("FST auto order must contain at least one strategy".to_string());
                }
                for (index, strategy) in self.auto_order.iter().enumerate() {
                    if self.auto_order[..index].contains(strategy) {
                        return Err(format!(
                            "duplicate strategy {} in FST auto order",
                            strategy.label()
                        ));
                    }
                }
                Ok(self.auto_order.clone())
            }
        }
    }

    /// Consume shared CLI options; returns false for an option belonging to the caller.
    pub fn parse_option(&mut self, args: &[String], index: &mut usize) -> Result<bool, String> {
        let arg = &args[*index];
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(n, v)| (n, Some(v)));
        if !Self::is_option(name) {
            return Ok(false);
        }
        let value = match inline {
            Some(value) => value,
            None => {
                *index += 1;
                args.get(*index)
                    .ok_or_else(|| format!("{name} requires a value"))?
            }
        };
        self.apply_option(name, value)?;
        *index += 1;
        Ok(true)
    }

    /// Whether `name` is one of the shared construction options.
    pub fn is_option(name: &str) -> bool {
        matches!(
            name,
            "--fst-strategy"
                | "--fst-auto-order"
                | "--fst-closure-work"
                | "--fst-structural-work"
                | "--fst-structural-bytes"
                | "--fst-closure-depth"
                | "--fst-derivation-depth"
                | "--fst-compound-depth"
        )
    }

    /// Applies one shared option whose value a caller's own parser already split off.
    pub fn apply_option(&mut self, name: &str, value: &str) -> Result<(), String> {
        match name {
            "--fst-strategy" => self.strategy = value.parse()?,
            "--fst-auto-order" => {
                self.auto_order = value.split(',').map(str::parse).collect::<Result<_, _>>()?
            }
            _ => {
                let limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("{name} requires a non-negative integer"))?;
                match name {
                    "--fst-closure-work" => self.bounds.closure_work = Some(limit),
                    "--fst-structural-work" => self.bounds.structural_work = Some(limit),
                    "--fst-structural-bytes" => self.bounds.structural_bytes = Some(limit),
                    "--fst-closure-depth" => self.bounds.closure_depth = Some(limit),
                    "--fst-compound-depth" => self.bounds.compound_depth = Some(limit),
                    "--fst-derivation-depth" => self.bounds.derivation_depth = Some(limit),
                    _ => return Err(format!("{name} is not a construction option")),
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StrategyRefusal {
    NotImplemented,
    Capability,
    Incomplete,
    LimitExceeded,
    LexcCompileFailed,
    InvalidConfiguration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstructionLimit {
    pub measure: String,
    pub value: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstructionAttempt {
    pub strategy: ConstructionStrategy,
    pub elapsed_millis: u64,
    /// Process high-water RSS at attempt end, including earlier attempts; unavailable off Linux.
    pub process_peak_rss_kib: Option<u64>,
    pub states: Option<i64>,
    pub arcs: Option<i64>,
    pub refusal: Option<StrategyRefusal>,
    /// Causes from the unchanged, deduplicated capability diagnostics.
    #[serde(default)]
    pub capability_causes: Vec<pg_health::capability::CapabilityRefusal>,
    /// Admission proposal-recall witnesses before deduplication. None means admission was not evaluated;
    /// Some(empty) means evaluated without witnesses. Other capability checks are not counted.
    #[serde(default)]
    pub proposal_recall_occurrences: Option<Vec<pg_health::capability::RefusalOccurrenceCount>>,
    pub detail: Option<String>,
    pub closure: Option<crate::emit_report::CharacterizationResult>,
    pub bound_refusal: Option<ConstructionLimit>,
    pub compile_phase: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstructionReport {
    pub requested_config: Option<FstCompileConfig>,
    pub config: Option<FstCompileConfig>,
    pub selected: Option<ConstructionStrategy>,
    pub attempts: Vec<ConstructionAttempt>,
    pub configuration_error: Option<String>,
}

pub fn process_peak_rss_kib() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status.lines().find_map(|line| {
            line.strip_prefix("VmHWM:")?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structural_limits_keep_defaults_and_resolve_each_override_once() {
        let defaults =
            StructuralClosureLimits::resolve(None, None, |_| Err(std::env::VarError::NotPresent))
                .unwrap();
        assert_eq!(defaults.work_limit, 100_000);
        assert_eq!(defaults.retained_bytes_limit, 16 * 1024 * 1024);
        let mut names = Vec::new();
        let limits = StructuralClosureLimits::resolve(None, None, |name| {
            names.push(name.to_string());
            Ok(if name == "HC_STRUCTURAL_CLOSURE_WORK_LIMIT" {
                "7"
            } else {
                "11"
            }
            .to_string())
        })
        .unwrap();
        assert_eq!((limits.work_limit, limits.retained_bytes_limit), (7, 11));
        assert_eq!(
            names,
            [
                "HC_STRUCTURAL_CLOSURE_WORK_LIMIT",
                "HC_STRUCTURAL_CLOSURE_BYTES_LIMIT"
            ]
        );
        let explicit = StructuralClosureLimits::resolve(Some(0), Some(19), |_| {
            panic!("explicit values must not read environment")
        })
        .unwrap();
        assert_eq!(
            (explicit.work_limit, explicit.retained_bytes_limit),
            (0, 19)
        );
        let mixed = StructuralClosureLimits::resolve(Some(23), None, |name| {
            assert_eq!(name, "HC_STRUCTURAL_CLOSURE_BYTES_LIMIT");
            Ok("29".to_string())
        })
        .unwrap();
        assert_eq!((mixed.work_limit, mixed.retained_bytes_limit), (23, 29));
    }

    #[test]
    fn malformed_structural_environment_is_refused_and_names_its_control() {
        for control in [
            "HC_STRUCTURAL_CLOSURE_WORK_LIMIT",
            "HC_STRUCTURAL_CLOSURE_BYTES_LIMIT",
        ] {
            let error = StructuralClosureLimits::resolve(None, None, |name| {
                if name == control {
                    Ok("bad".to_string())
                } else {
                    Err(std::env::VarError::NotPresent)
                }
            })
            .unwrap_err();
            assert!(error.contains(control));
        }
    }
}
