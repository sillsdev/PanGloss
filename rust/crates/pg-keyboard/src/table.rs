//! The sparse cost table of a layout.

use std::collections::BTreeMap;

use serde::Serialize;
use unicode_normalization::char::{canonical_combining_class, compose};
use unicode_normalization::UnicodeNormalization;

use crate::costs;
use crate::grid::{key_distance, key_position};
use crate::layouts::{Layer, Layout};

/// The cost of an operation the lists name no entry for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DefaultCosts {
    /// Substitution.
    pub sub: f64,
    /// An extra grapheme.
    pub ins: f64,
    /// A missing grapheme.
    pub del: f64,
    /// Two graphemes in the wrong order.
    pub trans: f64,
}

/// A `pangloss.costTable/1` document (`docs/formats/cost-table.md`); the JSON it serializes to is the wire form.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostTable {
    /// Always `pangloss.costTable`.
    pub schema: &'static str,
    /// Always 1.
    pub schema_version: u32,
    /// `cldr:<layout>@<version>` or `keyman:<id>@<version>`.
    pub id: String,
    /// The CLDR release and the cost model version.
    pub version: String,
    /// `cldr:<layout>` or `keyman:<id>@<version>`.
    pub source: String,
    /// What the lists do not name.
    pub default_costs: DefaultCosts,
    /// `sub[intended][typed]`; the geometry is symmetric, so both directions are listed.
    pub sub: BTreeMap<String, BTreeMap<String, f64>>,
    /// An extra grapheme, by typed grapheme.
    pub ins: BTreeMap<String, f64>,
    /// A missing grapheme, by intended grapheme.
    pub del: BTreeMap<String, f64>,
    /// Empty: transposition keeps `defaultCosts.trans`.
    pub trans: BTreeMap<String, BTreeMap<String, f64>>,
}

fn round(n: f64) -> f64 {
    (n * 1000.0).round() / 1000.0
}

/// A combining mark, by the same definition the engine uses for its edit units.
fn is_mark(c: char) -> bool {
    canonical_combining_class(c) != 0
        || matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// One edit unit, as the engine's `candidates::units` cuts NFD text: a character continues the unit before it when it is a
/// mark, or when the two compose (Bengali U+09CB is U+09C7 + U+09BE; Tamil U+0BCA is U+0BC6 + U+0BBE). Hangul jamo stay letters.
fn is_one_unit(nfd: &str) -> bool {
    let mut chars = nfd.chars();
    let Some(mut prev) = chars.next() else {
        return false;
    };
    chars.all(|c| {
        let continues = is_mark(c) || (!matches!(c as u32, 0x1100..=0x11FF) && compose(prev, c).is_some());
        prev = c;
        continues
    })
}

/// The NFC grapheme a key types, or `None` when it types nothing a word contains (space, control, several graphemes).
pub fn key_grapheme(typed: &str) -> Option<String> {
    let nfc: String = typed.nfc().collect();
    if nfc.is_empty()
        || nfc
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || is_format(c))
    {
        return None;
    }
    let nfd: String = nfc.nfd().collect();
    is_one_unit(&nfd).then_some(nfc)
}

fn is_format(c: char) -> bool {
    matches!(c as u32, 0x00AD | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFEFF)
}

/// The key `suggest` accepts for a grapheme: one unit, NFC, its own lowercase.
pub fn table_key(g: &str) -> Option<String> {
    let lower: String = g.nfc().collect::<String>().to_lowercase().nfc().collect();
    let nfd: String = lower.nfd().collect();
    (is_one_unit(&nfd) && lower.to_lowercase() == lower).then_some(lower)
}

/// Neighbours cost [`costs::SUB_ADJACENT`] by distance, a layer slip [`costs::LAYER_SWITCH`], keyed indels [`costs::INDEL_KEYED`].
pub fn build_cost_table(layout: &Layout) -> CostTable {
    let mut sub: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut ins = BTreeMap::new();
    let mut del = BTreeMap::new();
    let mut put = |intended: &str, typed: &str, cost: f64| {
        let (Some(i), Some(t)) = (table_key(intended), table_key(typed)) else {
            return;
        };
        if i == t {
            return;
        }
        let cell = sub
            .entry(i)
            .or_default()
            .entry(t)
            .or_insert(costs::DEFAULT_SUB);
        *cell = cell.min(round(cost));
    };
    let mut keys: Vec<(Layer, &str, String)> = Vec::new();
    for (layer, map) in &layout.layers {
        for (iso, typed) in map {
            if let (Some(g), Some(_)) = (key_grapheme(typed), key_position(iso)) {
                keys.push((*layer, iso, g));
            }
        }
    }
    for (_, _, g) in &keys {
        if let Some(k) = table_key(g) {
            ins.entry(k.clone()).or_insert(costs::INDEL_KEYED);
            del.entry(k).or_insert(costs::INDEL_KEYED);
        }
    }
    for (la, ia, ga) in &keys {
        for (lb, ib, gb) in &keys {
            if ga == gb {
                continue;
            }
            if la == lb {
                if let Some(d) = key_distance(ia, ib) {
                    if d > 0.0 && d <= costs::MAX_NEIGHBOUR_DISTANCE {
                        put(ga, gb, costs::SUB_ADJACENT * d.max(1.0));
                    }
                }
            } else if ia == ib {
                put(ga, gb, costs::LAYER_SWITCH);
            }
        }
    }
    CostTable {
        schema: "pangloss.costTable",
        schema_version: 1,
        id: if layout.source.contains('@') {
            layout.source.clone()
        } else {
            format!("{}@{}", layout.source, layout.version)
        },
        version: format!("{}+cost{}", layout.version, costs::COST_MODEL_VERSION),
        source: layout.source.clone(),
        default_costs: DefaultCosts {
            sub: costs::DEFAULT_SUB,
            ins: costs::DEFAULT_INS,
            del: costs::DEFAULT_DEL,
            trans: costs::TRANS,
        },
        sub,
        ins,
        del,
        trans: BTreeMap::new(),
    }
}
