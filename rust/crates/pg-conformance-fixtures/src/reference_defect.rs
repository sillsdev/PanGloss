//! The `reference-defect` word rows of the suite's `status.yaml`.

use crate::comparable_multiset;
use serde::Deserialize;

/// One `reference-defect` word row of the suite's `status.yaml`: a word the reference gets wrong today, with the answer a fixed reference gives (PROTOCOL.md section 12, `intended`). The owner rule (#725, ADR 0011) grades PanGloss on that answer, not on the reference's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceDefectRow {
    /// The suite test case, such as `edge-cases/metathesis-swap-then-gap`.
    pub case: String,
    pub word: String,
    /// The test case's named settings variant whose run this row grades; `None` grades the default run.
    pub variant: Option<String>,
    /// The `sillsdev/machine` issue or pull request.
    pub reference: String,
    /// The `intended` field as written: `no parse`, or the sorted signatures joined by `; `.
    pub intended: String,
}

impl ReferenceDefectRow {
    /// The `case word` key (`case word@variant` for a variant row) the gate reports and `PENDING_REFERENCE_DEFECT_ROWS` names.
    pub fn key(&self) -> String {
        match &self.variant {
            Some(variant) => format!("{} {}@{variant}", self.case, self.word),
            None => format!("{} {}", self.case, self.word),
        }
    }

    /// The intended answer as the comparable multiset a replay produces: empty for `no parse`.
    pub fn intended_multiset(&self) -> Vec<String> {
        intended_multiset(&self.intended)
            .unwrap_or_else(|e| panic!("{}: intended: {e}", self.key()))
    }
}

/// The signature multiset a status.yaml `intended` value names (PROTOCOL.md section 12): `no parse` is the empty multiset, anything else is signatures joined by `; `, repeats kept. Bracketed classes are order-normalized so they compare as sets (section 4).
pub fn intended_multiset(intended: &str) -> Result<Vec<String>, String> {
    if intended == "no parse" {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = intended.split("; ").collect();
    if let Some(bad) = parts
        .iter()
        .find(|p| p.is_empty() || p.trim() != **p || !p.contains('|') || p.contains(';'))
    {
        return Err(format!(
            "{bad:?} is not `no parse` or signatures joined by \"; \""
        ));
    }
    Ok(comparable_multiset(&parts))
}

/// Every `reference-defect` row from `status.yaml` text. Each is a word row with a well-formed `intended` (ADR 0011); a row without one, or naming a word twice, is an error.
pub fn parse_reference_defect_rows(yaml: &str) -> Result<Vec<ReferenceDefectRow>, String> {
    #[derive(Deserialize)]
    struct Status {
        #[serde(default)]
        exceptions: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        case: String,
        #[serde(default)]
        word: Option<String>,
        #[serde(default)]
        variant: Option<String>,
        kind: String,
        #[serde(default, rename = "ref")]
        reference: String,
        #[serde(default)]
        intended: Option<String>,
    }
    let status: Status = serde_yaml::from_str(yaml).map_err(|e| format!("status.yaml: {e}"))?;
    let mut rows: Vec<ReferenceDefectRow> = Vec::new();
    for r in status
        .exceptions
        .into_iter()
        .filter(|r| r.kind == "reference-defect")
    {
        let row = ReferenceDefectRow {
            word: r.word.ok_or_else(|| {
                format!("status.yaml: reference-defect row {} has no word", r.case)
            })?,
            intended: r.intended.ok_or_else(|| {
                format!(
                    "status.yaml: reference-defect row {} has no `intended`",
                    r.case
                )
            })?,
            case: r.case,
            variant: r.variant,
            reference: r.reference,
        };
        intended_multiset(&row.intended).map_err(|e| format!("status.yaml: {}: {e}", row.key()))?;
        if rows.iter().any(|o| o.key() == row.key()) {
            return Err(format!("status.yaml: {} appears twice", row.key()));
        }
        rows.push(row);
    }
    Ok(rows)
}

/// The rows of `rows` that name a word of the test case `case`, for replaying it (default-run and variant rows alike; each run takes its own).
pub fn rows_for_case<'a>(
    rows: &'a [ReferenceDefectRow],
    case: &str,
) -> Vec<&'a ReferenceDefectRow> {
    rows.iter().filter(|r| r.case == case).collect()
}

/// The rows (`case word`) of `rows` on replayed test cases that were never graded on `intended`, where `graded[i]` says row `i` was: the word is missing from the fixture's base words, or is skipped or guess-only there, so nothing compared PanGloss with the intended answer.
pub fn ungraded_reference_defect_rows(
    rows: &[ReferenceDefectRow],
    graded: &[bool],
    replayed_cases: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    rows.iter()
        .zip(graded)
        .filter(|(r, g)| !**g && replayed_cases.contains(&r.case))
        .map(|(r, _)| r.key())
        .collect()
}
