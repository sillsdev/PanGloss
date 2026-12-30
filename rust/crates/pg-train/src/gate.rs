//! Held-out deploy gate (`ADR 0038` §6) deciding whether an `MLM1` section may be emitted.

use serde::{Deserialize, Serialize};

/// Minimum corpus size (in verses) required before `MLM1` deployment is allowed.
pub const DEFAULT_MIN_VERSES: usize = 500;
/// Maximum allowed held-out `Δ NLL` (in nats); more negative is better.
pub const DEFAULT_MAX_DELTA_NLL: f64 = -0.30;
/// Minimum required recovery lift (in percentage points) over symbolic + `OpenDocCache`.
pub const DEFAULT_MIN_RECOVERY_LIFT_PP: f64 = 2.0;
/// Maximum allowed false-acceptance rate (`0.0..=1.0`).
pub const DEFAULT_MAX_FAR: f64 = 0.05;

/// Thresholds enforced by [`evaluate_deploy_gate`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeployGateConfig {
    pub min_verses: usize,
    pub max_delta_nll: f64,
    pub min_recovery_lift_pp: f64,
    pub max_far: f64,
}

impl Default for DeployGateConfig {
    fn default() -> Self {
        Self {
            min_verses: DEFAULT_MIN_VERSES,
            max_delta_nll: DEFAULT_MAX_DELTA_NLL,
            min_recovery_lift_pp: DEFAULT_MIN_RECOVERY_LIFT_PP,
            max_far: DEFAULT_MAX_FAR,
        }
    }
}

/// Held-out evaluation metrics fed into [`evaluate_deploy_gate`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldOutMetrics {
    pub corpus_verses: usize,
    pub delta_nll: f64,
    pub recovery_lift_pp: f64,
    pub far: f64,
}

/// Result of evaluating the automatic held-out deploy gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DeployGateVerdict {
    Pass,
    Skip { reasons: Vec<String> },
}

impl DeployGateVerdict {
    /// Returns `true` when every gate threshold passed.
    pub fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    /// Returns the collected skip reasons, or an empty slice on [`Self::Pass`].
    pub fn reasons(&self) -> &[String] {
        match self {
            Self::Pass => &[],
            Self::Skip { reasons } => reasons,
        }
    }
}

/// Evaluates all four deploy-gate thresholds and collects every failing reason.
pub fn evaluate_deploy_gate(
    config: &DeployGateConfig,
    metrics: &HeldOutMetrics,
) -> DeployGateVerdict {
    let mut reasons = Vec::new();

    if !config.max_delta_nll.is_finite() {
        reasons.push(format!(
            "config.max_delta_nll must be finite (got {})",
            config.max_delta_nll
        ));
    }
    if !config.min_recovery_lift_pp.is_finite() {
        reasons.push(format!(
            "config.min_recovery_lift_pp must be finite (got {})",
            config.min_recovery_lift_pp
        ));
    }
    if !config.max_far.is_finite() || config.max_far < 0.0 {
        reasons.push(format!(
            "config.max_far must be finite and non-negative (got {})",
            config.max_far
        ));
    }

    if metrics.corpus_verses < config.min_verses {
        reasons.push(format!(
            "corpus_verses {} is below min_verses {}",
            metrics.corpus_verses, config.min_verses
        ));
    }

    if !metrics.delta_nll.is_finite() {
        reasons.push(format!(
            "delta_nll must be finite (got {})",
            metrics.delta_nll
        ));
    } else if config.max_delta_nll.is_finite() && metrics.delta_nll > config.max_delta_nll {
        reasons.push(format!(
            "delta_nll {:.4} exceeds max_delta_nll {:.4}",
            metrics.delta_nll, config.max_delta_nll
        ));
    }

    if !metrics.recovery_lift_pp.is_finite() {
        reasons.push(format!(
            "recovery_lift_pp must be finite (got {})",
            metrics.recovery_lift_pp
        ));
    } else if config.min_recovery_lift_pp.is_finite()
        && metrics.recovery_lift_pp < config.min_recovery_lift_pp
    {
        reasons.push(format!(
            "recovery_lift_pp {:.4} is below min_recovery_lift_pp {:.4}",
            metrics.recovery_lift_pp, config.min_recovery_lift_pp
        ));
    }

    if !metrics.far.is_finite() {
        reasons.push(format!("far must be finite (got {})", metrics.far));
    } else if metrics.far < 0.0 {
        reasons.push(format!("far must be non-negative (got {})", metrics.far));
    } else if config.max_far.is_finite() && config.max_far >= 0.0 && metrics.far > config.max_far {
        reasons.push(format!(
            "far {:.4} exceeds max_far {:.4}",
            metrics.far, config.max_far
        ));
    }

    if reasons.is_empty() {
        DeployGateVerdict::Pass
    } else {
        DeployGateVerdict::Skip { reasons }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passing_metrics() -> HeldOutMetrics {
        HeldOutMetrics {
            corpus_verses: 1_000,
            delta_nll: -0.42,
            recovery_lift_pp: 3.1,
            far: 0.02,
        }
    }

    #[test]
    fn passes_when_all_thresholds_are_met() {
        let verdict = evaluate_deploy_gate(&DeployGateConfig::default(), &passing_metrics());
        assert_eq!(verdict, DeployGateVerdict::Pass);
        assert!(verdict.is_pass());
        assert!(verdict.reasons().is_empty());
    }

    #[test]
    fn passes_on_exact_inclusive_boundaries() {
        let config = DeployGateConfig::default();
        let metrics = HeldOutMetrics {
            corpus_verses: config.min_verses,
            delta_nll: config.max_delta_nll,
            recovery_lift_pp: config.min_recovery_lift_pp,
            far: config.max_far,
        };
        assert_eq!(
            evaluate_deploy_gate(&config, &metrics),
            DeployGateVerdict::Pass
        );

        let zero_far = HeldOutMetrics {
            far: 0.0,
            ..metrics
        };
        assert_eq!(
            evaluate_deploy_gate(&config, &zero_far),
            DeployGateVerdict::Pass
        );
    }

    #[test]
    fn collects_every_failing_threshold_reason() {
        let config = DeployGateConfig::default();
        let metrics = HeldOutMetrics {
            corpus_verses: 499,
            delta_nll: -0.29,
            recovery_lift_pp: 1.99,
            far: 0.051,
        };
        let verdict = evaluate_deploy_gate(&config, &metrics);
        assert!(!verdict.is_pass());
        let reasons = verdict.reasons();
        assert_eq!(reasons.len(), 4);
        assert!(reasons[0].contains("corpus_verses"));
        assert!(reasons[1].contains("delta_nll"));
        assert!(reasons[2].contains("recovery_lift_pp"));
        assert!(reasons[3].contains("far"));
    }

    #[test]
    fn rejects_non_finite_and_negative_far_metrics() {
        let config = DeployGateConfig::default();
        let cases = [
            (
                HeldOutMetrics {
                    delta_nll: f64::NAN,
                    ..passing_metrics()
                },
                "delta_nll",
            ),
            (
                HeldOutMetrics {
                    delta_nll: f64::NEG_INFINITY,
                    ..passing_metrics()
                },
                "delta_nll",
            ),
            (
                HeldOutMetrics {
                    recovery_lift_pp: f64::INFINITY,
                    ..passing_metrics()
                },
                "recovery_lift_pp",
            ),
            (
                HeldOutMetrics {
                    recovery_lift_pp: f64::NAN,
                    ..passing_metrics()
                },
                "recovery_lift_pp",
            ),
            (
                HeldOutMetrics {
                    far: f64::NAN,
                    ..passing_metrics()
                },
                "far",
            ),
            (
                HeldOutMetrics {
                    far: f64::INFINITY,
                    ..passing_metrics()
                },
                "far",
            ),
            (
                HeldOutMetrics {
                    far: -0.001,
                    ..passing_metrics()
                },
                "non-negative",
            ),
        ];

        for (metrics, expected_fragment) in cases {
            let verdict = evaluate_deploy_gate(&config, &metrics);
            assert!(!verdict.is_pass(), "expected skip for {metrics:?}");
            assert!(
                verdict
                    .reasons()
                    .iter()
                    .any(|r| r.contains(expected_fragment)),
                "expected reason containing {expected_fragment:?}, got {:?}",
                verdict.reasons()
            );
        }
    }

    #[test]
    fn verdict_serializes_and_round_trips_as_tagged_json() {
        let pass_json = serde_json::to_string(&DeployGateVerdict::Pass).unwrap();
        assert_eq!(pass_json, r#"{"status":"pass"}"#);
        assert_eq!(
            serde_json::from_str::<DeployGateVerdict>(&pass_json).unwrap(),
            DeployGateVerdict::Pass
        );

        let skip = DeployGateVerdict::Skip {
            reasons: vec!["thin corpus".to_string()],
        };
        let skip_json = serde_json::to_string(&skip).unwrap();
        assert_eq!(
            serde_json::from_str::<DeployGateVerdict>(&skip_json).unwrap(),
            skip
        );
    }

    #[test]
    fn rejects_invalid_config_thresholds() {
        let config = DeployGateConfig {
            min_verses: 500,
            max_delta_nll: f64::NAN,
            min_recovery_lift_pp: f64::INFINITY,
            max_far: -0.1,
        };
        let verdict = evaluate_deploy_gate(&config, &passing_metrics());
        assert_eq!(verdict.reasons().len(), 3);
    }

    #[test]
    fn config_deserializes_partial_json_with_defaults() {
        let cfg: DeployGateConfig = serde_json::from_str(r#"{"min_verses": 250}"#).unwrap();
        assert_eq!(cfg.min_verses, 250);
        assert_eq!(cfg.max_delta_nll, DEFAULT_MAX_DELTA_NLL);
        assert_eq!(cfg.min_recovery_lift_pp, DEFAULT_MIN_RECOVERY_LIFT_PP);
        assert_eq!(cfg.max_far, DEFAULT_MAX_FAR);
    }
}
