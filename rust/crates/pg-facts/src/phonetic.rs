//! The sound-alike pairs of the compiled grammar (`phonetic_pair`, `phonetic_skipped_rule`): the same derivation `suggest` uses, so the file and the service never disagree.

use pg_grammar::model::Grammar;
use pg_rules::phonetic_pairs::derive_phonetic_pairs;
use rusqlite::{params, Transaction};

use crate::FactsError;

/// Writes every pair and every skipped rule; writes nothing when the compile was refused (`grammar` is `None`).
pub(crate) fn insert(tx: &Transaction<'_>, grammar: Option<&Grammar>) -> Result<(), FactsError> {
    let Some(grammar) = grammar else {
        return Ok(());
    };
    let derived = derive_phonetic_pairs(grammar);
    for (ordinal, pair) in derived.pairs.iter().enumerate() {
        crate::sql::execute(
            tx,
            "INSERT INTO phonetic_pair(ordinal, source, from_code, to_code, bidirectional, rule_name, table_ordinal) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                ordinal as i64,
                pair.source.as_str(),
                pair.from,
                pair.to,
                i64::from(pair.bidirectional),
                pair.rule,
                pair.table as i64,
            ],
        )?;
    }
    for (ordinal, skipped) in derived.skipped.iter().enumerate() {
        crate::sql::execute(
            tx,
            "INSERT INTO phonetic_skipped_rule(ordinal, rule_name, subrule_ordinal, reason_code, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ordinal as i64,
                skipped.rule,
                skipped.subrule.map(|i| i as i64),
                skipped.reason.code(),
                skipped.reason.detail(),
            ],
        )?;
    }
    Ok(())
}
