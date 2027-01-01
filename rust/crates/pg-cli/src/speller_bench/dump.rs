//! Deterministic JSONL writer for `pangloss speller-bench --dump-cases`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use super::corrupt::TIER_KEYS;

/// One evaluated isolated-word test case written by `--dump-cases`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum DumpedCase {
    Check {
        bucket: &'static str,
        word: String,
        expected_valid: bool,
    },
    Suggest {
        bucket: String,
        typo: String,
        gold: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        edit_distance: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        freq: Option<u64>,
    },
}

fn tier_edit_distance(tier: &str) -> Option<u8> {
    match tier {
        "tier0" | "tier0_diacritic" | "tier0_case" => Some(0),
        "d1_kbd" | "d1_kbd_alpha" | "d1_rand" | "rare_inflected_d1" => Some(1),
        "d2" => Some(2),
        _ => None,
    }
}

/// Checks obvious writability failures before a potentially long benchmark run.
pub(crate) fn check_target_writable(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("write --dump-cases: path is empty".to_string());
    }
    let p = Path::new(path);
    if p.is_dir() {
        return Err(format!("write {path}: target is a directory"));
    }
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(format!(
                "write {path}: parent directory does not exist: {}",
                parent.display()
            ));
        }
    }
    Ok(())
}

/// Serializes every evaluated `far` and suggest-tier test case to deterministic UTF-8 JSONL.
pub(crate) fn format_cases_jsonl(
    never_forms: &[String],
    corpus: &[(String, u64)],
    tiers: &BTreeMap<String, Vec<(String, String)>>,
) -> Result<String, String> {
    let corpus_freq: BTreeMap<&str, u64> = corpus.iter().map(|(w, c)| (w.as_str(), *c)).collect();
    let mut out = String::new();
    let mut push = |row: &DumpedCase| -> Result<(), String> {
        let line = serde_json::to_string(row).map_err(|e| format!("serialize case: {e}"))?;
        out.push_str(&line);
        out.push('\n');
        Ok(())
    };

    for word in never_forms {
        push(&DumpedCase::Check {
            bucket: "far",
            word: word.clone(),
            expected_valid: false,
        })?;
    }

    for tier in TIER_KEYS {
        if let Some(pairs) = tiers.get(tier) {
            let edit_distance = tier_edit_distance(tier);
            for (typo, gold) in pairs {
                push(&DumpedCase::Suggest {
                    bucket: tier.to_string(),
                    typo: typo.clone(),
                    gold: gold.clone(),
                    edit_distance,
                    freq: corpus_freq.get(gold.as_str()).copied(),
                })?;
            }
        }
    }

    for (tier, pairs) in tiers {
        if TIER_KEYS.contains(&tier.as_str()) {
            continue;
        }
        let edit_distance = tier_edit_distance(tier);
        for (typo, gold) in pairs {
            push(&DumpedCase::Suggest {
                bucket: tier.clone(),
                typo: typo.clone(),
                gold: gold.clone(),
                edit_distance,
                freq: corpus_freq.get(gold.as_str()).copied(),
            })?;
        }
    }

    Ok(out)
}

/// Writes evaluated isolated-word test cases to `path` as UTF-8 JSONL.
pub(crate) fn write_cases_jsonl(
    path: &str,
    never_forms: &[String],
    corpus: &[(String, u64)],
    tiers: &BTreeMap<String, Vec<(String, String)>>,
) -> Result<(), String> {
    let jsonl = format_cases_jsonl(never_forms, corpus, tiers)?;
    std::fs::write(path, jsonl).map_err(|e| format!("write {path}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn format_cases_jsonl_preserves_order_counts_and_schema() {
        let never = vec!["qqq".to_string(), "zzz".to_string()];
        let corpus = vec![
            ("kat".to_string(), 12),
            ("tak".to_string(), 9),
            ("caf\u{00E9}".to_string(), 4),
        ];
        let tiers = BTreeMap::from([
            (
                "tier0".to_string(),
                vec![("Kat".to_string(), "kat".to_string())],
            ),
            (
                "tier0_diacritic".to_string(),
                vec![("cafe".to_string(), "caf\u{00E9}".to_string())],
            ),
            (
                "tier0_case".to_string(),
                vec![("KAT".to_string(), "kat".to_string())],
            ),
            (
                "d1_kbd".to_string(),
                vec![("jat".to_string(), "kat".to_string())],
            ),
            (
                "d1_kbd_alpha".to_string(),
                vec![("lat".to_string(), "kat".to_string())],
            ),
            (
                "d1_rand".to_string(),
                vec![("kt".to_string(), "kat".to_string())],
            ),
            (
                "d2".to_string(),
                vec![("jta".to_string(), "kat".to_string())],
            ),
            (
                "rare_inflected_d1".to_string(),
                vec![("tok".to_string(), "tak".to_string())],
            ),
            (
                "extra_tier".to_string(),
                vec![("unk".to_string(), "missing".to_string())],
            ),
        ]);

        let text = format_cases_jsonl(&never, &corpus, &tiers).expect("format jsonl");
        let rows: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid json line"))
            .collect();
        assert_eq!(rows.len(), 11);
        assert_eq!(
            rows[0],
            serde_json::json!({"bucket": "far", "word": "qqq", "expected_valid": false})
        );
        assert_eq!(
            rows[1],
            serde_json::json!({"bucket": "far", "word": "zzz", "expected_valid": false})
        );
        assert_eq!(
            rows[2],
            serde_json::json!({"bucket": "tier0", "typo": "Kat", "gold": "kat", "edit_distance": 0, "freq": 12})
        );
        assert_eq!(
            rows[3],
            serde_json::json!({"bucket": "d1_kbd", "typo": "jat", "gold": "kat", "edit_distance": 1, "freq": 12})
        );
        assert_eq!(
            rows[4],
            serde_json::json!({"bucket": "d1_rand", "typo": "kt", "gold": "kat", "edit_distance": 1, "freq": 12})
        );
        assert_eq!(
            rows[5],
            serde_json::json!({"bucket": "d2", "typo": "jta", "gold": "kat", "edit_distance": 2, "freq": 12})
        );
        assert_eq!(
            rows[6],
            serde_json::json!({"bucket": "rare_inflected_d1", "typo": "tok", "gold": "tak", "edit_distance": 1, "freq": 9})
        );
        assert_eq!(
            rows[7],
            serde_json::json!({"bucket": "tier0_diacritic", "typo": "cafe", "gold": "caf\u{00E9}", "edit_distance": 0, "freq": 4})
        );
        assert_eq!(
            rows[8],
            serde_json::json!({"bucket": "tier0_case", "typo": "KAT", "gold": "kat", "edit_distance": 0, "freq": 12})
        );
        assert_eq!(
            rows[9],
            serde_json::json!({"bucket": "d1_kbd_alpha", "typo": "lat", "gold": "kat", "edit_distance": 1, "freq": 12})
        );
        assert_eq!(
            rows[10],
            serde_json::json!({"bucket": "extra_tier", "typo": "unk", "gold": "missing"})
        );
    }

    #[test]
    fn check_target_writable_rejects_empty_dir_and_missing_parent() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(check_target_writable("").is_err());
        assert!(check_target_writable(&dir.path().display().to_string()).is_err());
        let missing = dir.path().join("no_such_dir").join("cases.jsonl");
        assert!(check_target_writable(&missing.display().to_string()).is_err());
        let ok = dir.path().join("cases.jsonl");
        assert!(check_target_writable(&ok.display().to_string()).is_ok());
    }
}
