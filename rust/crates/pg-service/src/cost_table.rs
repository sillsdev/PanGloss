//! `pangloss.costTable/1`: sparse weighted edit costs for `suggest`. Wire shape and meaning: `docs/formats/cost-table.md`.
//! The table says how likely each edit is as a typing slip; it holds numbers only and PanGloss reads no keyboard data.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::candidates::{self, EditOp};

/// The `schema` a table names.
pub const SCHEMA: &str = "pangloss.costTable";
/// The `schemaVersion` a table names.
pub const SCHEMA_VERSION: u32 = 1;
/// A cost is held as a whole number of these, so sums and ties are exact.
pub(crate) const UNIT: u64 = 1_000_000;
/// The largest cost one operation may have.
pub const MAX_COST: f64 = 100.0;
/// The most listed costs a table may carry, all four operations together.
pub const MAX_ENTRIES: usize = 20_000;
/// The longest `id` or `version`, in characters.
pub const MAX_LABEL_CHARS: usize = 128;
/// The longest `from` or `to` string in a confusable rewrite rule, in characters.
pub const MAX_CONFUSABLE_CHARS: usize = 16;
/// The compiled tables kept by content hash.
pub(crate) const KEPT_TABLES: usize = 8;

/// A multi-character confusable rewrite rule (`from` typed, `to` intended) and its edit cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConfusablePair {
    /// Typed substring to match on grapheme boundaries (1 to 16 chars, NFC, lowercase).
    pub from: String,
    /// Intended replacement substring (1 to 16 chars, NFC, lowercase).
    pub to: String,
    /// Rewrite cost from 0 to 100.
    pub cost: f64,
}

/// The cost of an operation no entry lists; absent members are 1.0 (`trans` 0.8).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DefaultCosts {
    /// Substituting one grapheme for another; absent is 1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub: Option<f64>,
    /// A grapheme typed that was not meant; absent is 1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ins: Option<f64>,
    /// A grapheme meant and not typed; absent is 1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub del: Option<f64>,
    /// Two adjacent graphemes typed in the wrong order; absent is 0.8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trans: Option<f64>,
}

/// A `pangloss.costTable/1` document, as it arrives in a request's `costTable`.
///
/// Keys are one grapheme (a base character and its combining marks; letters, apostrophes and tone letters included), NFC,
/// lowercase, because the search runs on lowercased text. Turkish İ is written as its lowercase: `i` for a `tr` or `az` grammar (whose `I` is written `ı`), else `i` + U+0307. The typist's slip is described from the intended
/// text: `sub[intended][typed]`, `ins[typed]` (an extra grapheme), `del[intended]` (a missing one) and
/// `trans[first intended][second intended]` (typed in the other order).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CostTableWire {
    /// Always `pangloss.costTable`.
    pub schema: String,
    /// Always 1.
    pub schema_version: u32,
    /// What the table is called, for logs and the producer's own bookkeeping; at most 128 characters.
    pub id: String,
    /// The producer's version of this table; at most 128 characters.
    pub version: String,
    /// Where the costs came from: `cldr:<layout>`, `keyman:<id>@<version>` or `user`.
    pub source: String,
    /// Costs for edits the lists below do not name.
    #[serde(default)]
    pub default_costs: DefaultCosts,
    /// Substitution costs by intended grapheme, then typed grapheme.
    #[serde(default)]
    pub sub: BTreeMap<String, BTreeMap<String, f64>>,
    /// Extra-grapheme costs by typed grapheme.
    #[serde(default)]
    pub ins: BTreeMap<String, f64>,
    /// Missing-grapheme costs by intended grapheme.
    #[serde(default)]
    pub del: BTreeMap<String, f64>,
    /// Transposition costs by first, then second intended grapheme.
    #[serde(default)]
    pub trans: BTreeMap<String, BTreeMap<String, f64>>,
    /// Optional multi-character confusable rewrite rules (`from` typed to `to` intended).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confusables: Vec<ConfusablePair>,
}

fn cost_error(path: &str, value: f64) -> String {
    format!("\"{path}\" must be a number from 0 to {MAX_COST}, not {value}")
}

fn check_cost(path: impl Fn() -> String, value: f64) -> Result<u64, String> {
    if !value.is_finite() || !(0.0..=MAX_COST).contains(&value) {
        return Err(cost_error(&path(), value));
    }
    Ok((value * UNIT as f64).round() as u64)
}

/// A non-empty lowercase NFC substring of at most `MAX_CONFUSABLE_CHARS` chars without whitespace, control, or bare combining marks, returned in NFD.
fn confusable_text(path: &str, value: &str) -> Result<String, String> {
    let chars = value.chars().count();
    if chars == 0 || chars > MAX_CONFUSABLE_CHARS {
        return Err(format!(
            "\"{path}\" must be 1 to {MAX_CONFUSABLE_CHARS} characters"
        ));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "\"{path}\" value {value:?} must not contain whitespace or control characters"
        ));
    }
    let nfc: String = value.nfc().collect();
    let lower = value.to_lowercase();
    if nfc == value && lower != value {
        let lower_nfc: String = lower.nfc().collect();
        return Err(format!(
            "\"{path}\" value {value:?} must be lowercase: use {lower_nfc:?}"
        ));
    }
    if nfc != value || lower != value {
        return Err(format!(
            "\"{path}\" value {value:?} must be lowercase NFC text"
        ));
    }
    let nfd: String = value.nfd().collect();
    if candidates::units(&nfd).iter().any(|u| {
        u.chars()
            .next()
            .is_some_and(|c| candidates::is_mark(c) && !candidates::is_virama(c))
    }) {
        return Err(format!(
            "\"{path}\" value {value:?} must not contain bare combining marks"
        ));
    }
    Ok(nfd)
}

/// The key as NFD, when it is one NFC lowercase grapheme.
fn grapheme(path: &str, key: &str) -> Result<String, String> {
    let nfd: String = key.nfd().collect();
    let one = candidates::units(&nfd).len() == 1;
    let nfc: String = key.nfc().collect();
    let lower = key.to_lowercase();
    if one && nfc == key && lower != key {
        let lower_nfc: String = lower.nfc().collect();
        return Err(format!(
            "\"{path}\" key {key:?} must be lowercase: use {lower_nfc:?}"
        ));
    }
    if !one || nfc != key || lower != key {
        return Err(format!(
            "\"{path}\" key {key:?} must be one lowercase grapheme in NFC (a base character and its combining marks)"
        ));
    }
    Ok(nfd)
}

fn label(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.chars().count() > MAX_LABEL_CHARS {
        return Err(format!(
            "\"costTable.{field}\" must be 1 to {MAX_LABEL_CHARS} characters"
        ));
    }
    Ok(())
}

fn source(value: &str) -> Result<(), String> {
    let named = |prefix: &str| {
        value
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty())
    };
    let keyman = value
        .strip_prefix("keyman:")
        .and_then(|rest| rest.split_once('@'))
        .is_some_and(|(id, version)| !id.is_empty() && !version.is_empty());
    if value == "user" || named("cldr:") || keyman {
        Ok(())
    } else {
        Err(format!(
            "\"costTable.source\" must be \"cldr:<layout>\", \"keyman:<id>@<version>\" or \"user\", not {value:?}"
        ))
    }
}

/// A validated confusable rewrite rule stored as NFD unit slices for matching.
#[derive(Debug)]
pub(crate) struct CompiledConfusable {
    pub(crate) from: Vec<String>,
    pub(crate) to: Vec<String>,
    pub(crate) cost: u64,
}

/// A validated table, keyed by NFD unit, ready to price edits.
#[derive(Debug)]
pub(crate) struct CostTable {
    default_sub: u64,
    default_ins: u64,
    default_del: u64,
    default_trans: u64,
    cheapest_edit: u64,
    content_hash: Option<[u8; 32]>,
    /// Every unit the table names, numbered, so a lookup hashes two small integers and allocates nothing.
    ids: HashMap<String, u32>,
    sub: HashMap<(u32, u32), u64>,
    ins: HashMap<u32, u64>,
    del: HashMap<u32, u64>,
    trans: HashMap<(u32, u32), u64>,
    confusables: Vec<CompiledConfusable>,
    obeys_triangle_inequality: bool,
}

impl CostTableWire {
    /// Checks every field without allocating compiled maps; the error names the first one at fault.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_header()?;
        for (intended, typed) in &self.sub {
            for (key, value) in typed {
                check_cost(|| format!("costTable.sub.{intended}.{key}"), *value)?;
            }
        }
        for (name, from) in [("ins", &self.ins), ("del", &self.del)] {
            for (key, value) in from {
                check_cost(|| format!("costTable.{name}.{key}"), *value)?;
            }
        }
        for (first, seconds) in &self.trans {
            for (key, value) in seconds {
                check_cost(|| format!("costTable.trans.{first}.{key}"), *value)?;
            }
        }
        for (i, pair) in self.confusables.iter().enumerate() {
            check_cost(|| format!("costTable.confusables[{i}].cost"), pair.cost)?;
        }
        Ok(())
    }

    /// Compiles the table directly for unit tests without a process-wide cache.
    #[cfg(test)]
    pub(crate) fn compiled(&self) -> Result<std::sync::Arc<CostTable>, String> {
        self.compile().map(std::sync::Arc::new)
    }

    /// Validates header fields, entry cap, keys, and default costs, returning `[sub, ins, del, trans]`.
    fn validate_header(&self) -> Result<[u64; 4], String> {
        if self.schema != SCHEMA {
            return Err(format!(
                "\"costTable.schema\" must be \"{SCHEMA}\", not {:?}",
                self.schema
            ));
        }
        if self.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "\"costTable.schemaVersion\" must be {SCHEMA_VERSION}, not {}",
                self.schema_version
            ));
        }
        label("id", &self.id)?;
        label("version", &self.version)?;
        source(&self.source)?;
        let listed = self.sub.values().map(BTreeMap::len).sum::<usize>()
            + self.trans.values().map(BTreeMap::len).sum::<usize>()
            + self.ins.len()
            + self.del.len()
            + self.confusables.len();
        if listed > MAX_ENTRIES {
            return Err(format!(
                "\"costTable\" lists {listed} costs; at most {MAX_ENTRIES}"
            ));
        }
        self.check_keys()?;
        let default = |name: &str, value: Option<f64>, fallback: f64| {
            check_cost(
                || format!("costTable.defaultCosts.{name}"),
                value.unwrap_or(fallback),
            )
        };
        let defaults = &self.default_costs;
        Ok([
            default("sub", defaults.sub, 1.0)?,
            default("ins", defaults.ins, 1.0)?,
            default("del", defaults.del, 1.0)?,
            default("trans", defaults.trans, 0.8)?,
        ])
    }

    fn compile(&self) -> Result<CostTable, String> {
        let [default_sub, default_ins, default_del, default_trans] = self.validate_header()?;
        let mut table = CostTable {
            default_sub,
            default_ins,
            default_del,
            default_trans,
            cheapest_edit: default_sub
                .min(default_ins)
                .min(default_del)
                .min(default_trans),
            content_hash: None,
            ids: HashMap::new(),
            sub: HashMap::new(),
            ins: HashMap::new(),
            del: HashMap::new(),
            trans: HashMap::new(),
            confusables: Vec::new(),
            obeys_triangle_inequality: false,
        };
        for (intended, typed) in &self.sub {
            let a = grapheme("costTable.sub", intended)?;
            for (key, value) in typed {
                let path = || format!("costTable.sub.{intended}.{key}");
                let b = grapheme(&path(), key)?;
                let cost = check_cost(path, *value)?;
                let pair = (table.id_of(&a), table.id_of(&b));
                table.cheapest_edit = table.cheapest_edit.min(cost);
                table.sub.insert(pair, cost);
            }
        }
        for (name, from) in [("ins", &self.ins), ("del", &self.del)] {
            for (key, value) in from {
                let path = || format!("costTable.{name}.{key}");
                let unit = grapheme(&path(), key)?;
                let cost = check_cost(path, *value)?;
                let id = table.id_of(&unit);
                table.cheapest_edit = table.cheapest_edit.min(cost);
                if name == "ins" {
                    &mut table.ins
                } else {
                    &mut table.del
                }
                .insert(id, cost);
            }
        }
        for (first, seconds) in &self.trans {
            let a = grapheme("costTable.trans", first)?;
            for (key, value) in seconds {
                let path = || format!("costTable.trans.{first}.{key}");
                let b = grapheme(&path(), key)?;
                let cost = check_cost(path, *value)?;
                let pair = (table.id_of(&a), table.id_of(&b));
                table.cheapest_edit = table.cheapest_edit.min(cost);
                table.trans.insert(pair, cost);
            }
        }
        for (i, pair) in self.confusables.iter().enumerate() {
            let from_nfd: String = pair.from.nfd().collect();
            let to_nfd: String = pair.to.nfd().collect();
            let cost = check_cost(|| format!("costTable.confusables[{i}].cost"), pair.cost)?;
            let from = candidates::units(&from_nfd)
                .into_iter()
                .map(str::to_string)
                .collect();
            let to = candidates::units(&to_nfd)
                .into_iter()
                .map(str::to_string)
                .collect();
            table
                .confusables
                .push(CompiledConfusable { from, to, cost });
        }
        table.obeys_triangle_inequality = table.compute_obeys_triangle_inequality();
        Ok(table)
    }

    /// Every key that is not one lowercase NFC grapheme, all named in one refusal so a client can report them together.
    fn check_keys(&self) -> Result<(), String> {
        let mut bad: Vec<String> = Vec::new();
        let mut check = |path: String, key: &str| {
            if let Err(e) = grapheme(&path, key) {
                bad.push(e);
            }
        };
        for (intended, typed) in &self.sub {
            check("costTable.sub".to_string(), intended);
            for key in typed.keys() {
                check(format!("costTable.sub.{intended}.{key}"), key);
            }
        }
        for (name, keys) in [("ins", &self.ins), ("del", &self.del)] {
            for key in keys.keys() {
                check(format!("costTable.{name}.{key}"), key);
            }
        }
        for (first, seconds) in &self.trans {
            check("costTable.trans".to_string(), first);
            for key in seconds.keys() {
                check(format!("costTable.trans.{first}.{key}"), key);
            }
        }
        for (i, pair) in self.confusables.iter().enumerate() {
            if let Err(e) = confusable_text(&format!("costTable.confusables[{i}].from"), &pair.from)
            {
                bad.push(e);
            }
            if let Err(e) = confusable_text(&format!("costTable.confusables[{i}].to"), &pair.to) {
                bad.push(e);
            }
            if pair.from == pair.to {
                bad.push(format!(
                    "\"costTable.confusables[{i}]\" must rewrite to a different string, not {:?}",
                    pair.from
                ));
            }
        }
        bad.dedup();
        if bad.is_empty() {
            Ok(())
        } else {
            Err(bad.join("; "))
        }
    }

    /// The SHA-256 of the table's canonical JSON: the same content in any key order is one hash.
    pub(crate) fn content_hash(&self) -> [u8; 32] {
        struct DigestWriter(Sha256);
        impl std::io::Write for DigestWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.update(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writer = DigestWriter(Sha256::new());
        serde_json::to_writer(&mut writer, self).expect("a cost table serializes");
        writer.0.finalize().into()
    }

    /// Lowercase hex encoding of `content_hash` for string cache keys.
    pub(crate) fn content_hash_hex(&self) -> String {
        use std::fmt::Write;
        let hash = self.content_hash();
        let mut out = String::with_capacity(hash.len() * 2);
        for b in hash {
            write!(&mut out, "{b:02x}").expect("writing to a String cannot fail");
        }
        out
    }
}

impl CostTable {
    /// A table that lists nothing: every substitution, extra letter, missing letter and swap costs the given number of [`UNIT`]s.
    pub(crate) fn flat([sub, ins, del, trans]: [u64; 4]) -> Self {
        let mut table = Self {
            default_sub: sub,
            default_ins: ins,
            default_del: del,
            default_trans: trans,
            cheapest_edit: sub.min(ins).min(del).min(trans),
            content_hash: None,
            ids: HashMap::new(),
            sub: HashMap::new(),
            ins: HashMap::new(),
            del: HashMap::new(),
            trans: HashMap::new(),
            confusables: Vec::new(),
            obeys_triangle_inequality: false,
        };
        table.obeys_triangle_inequality = table.compute_obeys_triangle_inequality();
        table
    }

    /// The canonical JSON SHA-256 recorded when compiled through `CostTables`, if any.
    pub(crate) fn content_hash(&self) -> Option<[u8; 32]> {
        self.content_hash
    }

    pub(crate) fn confusables(&self) -> &[CompiledConfusable] {
        &self.confusables
    }

    /// The cheapest confusable rewrite cost, in [`UNIT`]s, when the table lists any.
    pub(crate) fn min_confusable(&self) -> Option<u64> {
        self.confusables.iter().map(|c| c.cost).min()
    }

    /// True when the table guarantees no 2-edit sequence or confusable rewrite can undercut any 1-edit operation.
    pub(crate) fn obeys_triangle_inequality(&self) -> bool {
        self.obeys_triangle_inequality
    }

    /// True when no confusables exist and twice the cheapest single edit is at least the costliest single edit.
    fn compute_obeys_triangle_inequality(&self) -> bool {
        if !self.confusables.is_empty() {
            return false;
        }
        let max_cost = [&self.sub, &self.trans]
            .into_iter()
            .flat_map(|m| m.values())
            .chain(self.ins.values())
            .chain(self.del.values())
            .chain([
                &self.default_sub,
                &self.default_ins,
                &self.default_del,
                &self.default_trans,
            ])
            .copied()
            .max()
            .unwrap_or(0);
        2u64.saturating_mul(self.cheapest_edit) >= max_cost
    }

    /// The number of `unit`, assigning the next one when the table has not seen it.
    fn id_of(&mut self, unit: &str) -> u32 {
        let next = self.ids.len() as u32;
        *self.ids.entry(unit.to_string()).or_insert(next)
    }

    /// What one edit costs, in [`UNIT`]s. A unit the table never names costs the default without a second lookup.
    pub(crate) fn cost(&self, op: EditOp<'_>) -> u64 {
        let id = |unit: &str| self.ids.get(unit).copied();
        let pair = |a: &str, b: &str| Some((id(a)?, id(b)?));
        match op {
            EditOp::Transpose { first, second } => pair(second, first)
                .and_then(|k| self.trans.get(&k))
                .copied()
                .unwrap_or(self.default_trans),
            EditOp::Delete { unit } => id(unit)
                .and_then(|k| self.ins.get(&k))
                .copied()
                .unwrap_or(self.default_ins),
            EditOp::Insert { unit } => id(unit)
                .and_then(|k| self.del.get(&k))
                .copied()
                .unwrap_or(self.default_del),
            EditOp::Substitute { from, to } => pair(to, from)
                .and_then(|k| self.sub.get(&k))
                .copied()
                .unwrap_or(self.default_sub),
        }
    }

    /// The cheapest one edit can cost, in [`UNIT`]s: no two edits cost less than twice this.
    pub(crate) fn cheapest_edit(&self) -> u64 {
        self.cheapest_edit
    }

    /// The cost `max_cost` names, in [`UNIT`]s.
    pub(crate) fn units_of(cost: f64) -> u64 {
        (cost * UNIT as f64).round() as u64
    }
}

/// The compiled tables held, by content hash, oldest dropped first.
#[derive(Debug, Default)]
pub(crate) struct CostTables {
    kept: Vec<([u8; 32], std::sync::Arc<CostTable>)>,
}

impl CostTables {
    pub(crate) const fn new() -> Self {
        CostTables { kept: Vec::new() }
    }

    /// The compiled table for `wire`, compiled once per distinct content.
    pub(crate) fn get(
        &mut self,
        wire: &CostTableWire,
    ) -> Result<std::sync::Arc<CostTable>, String> {
        let hash = wire.content_hash();
        if let Some((_, table)) = self.kept.iter().find(|(h, _)| *h == hash) {
            return Ok(table.clone());
        }
        let mut compiled = wire.compile()?;
        compiled.content_hash = Some(hash);
        let table = std::sync::Arc::new(compiled);
        if self.kept.len() >= KEPT_TABLES {
            self.kept.remove(0);
        }
        self.kept.push((hash, table.clone()));
        Ok(table)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.kept.len()
    }
}

#[cfg(test)]
#[path = "cost_table_tests.rs"]
mod tests;
