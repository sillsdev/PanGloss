//! `readings-histogram --grammar`: the objects each Reading of a `batch` TSV uses, and how each extra Reading differs from the first (#396).

use std::collections::{BTreeMap, HashMap};

use pg_grammar::model::Grammar;
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_parse::pins::{build_morpheme_owners, MorphemeOwner};

/// Words listed in full when `--limit` is not given.
pub(super) const DEFAULT_LIMIT: usize = 100;

/// What a Reading's morph token names in the grammar; the strings match `stats --group object` kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    LexEntry,
    MorphRule,
    /// Not a morpheme of this grammar, in a row the run did not mark guessed: a TSV from another grammar.
    Unresolved,
    /// Not a morpheme of this grammar, in a row marked `guessed` by `--guess`: the fabricated root.
    GuessedRoot,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::LexEntry => "lex_entry",
            Kind::MorphRule => "morph_rule",
            Kind::Unresolved => "unresolved",
            Kind::GuessedRoot => "guessed_root",
        }
    }
}

/// Maps the morph ids a signature is made of to the grammar object that owns each.
pub(super) struct Resolver {
    by_key: HashMap<String, (Kind, String)>,
}

impl Resolver {
    pub(super) fn new(grammar: &Grammar) -> Self {
        let identities = StatsIdentityCatalog::new(grammar);
        let owners = build_morpheme_owners(grammar);
        let mut by_key = HashMap::new();
        for (index, info) in grammar.morphemes.iter().enumerate() {
            let resolved = match owners[index] {
                Some(MorphemeOwner::LexEntry(id)) => {
                    (Kind::LexEntry, identities.lex_entry(id).key.clone())
                }
                Some(MorphemeOwner::MRule(id)) => {
                    (Kind::MorphRule, identities.morph_rule(id).key.clone())
                }
                None => continue,
            };
            // The morph id is what a signature prints; a morpheme without one prints nothing.
            if let Some(morph_id) = &info.morph_id {
                by_key.entry(morph_id.clone()).or_insert(resolved);
            }
        }
        Self { by_key }
    }

    fn kind(&self, token: &str, guessed: bool) -> Kind {
        self.by_key.get(token).map_or(
            if guessed {
                Kind::GuessedRoot
            } else {
                Kind::Unresolved
            },
            |(kind, _)| *kind,
        )
    }
}

/// The morph tokens of each Reading in a signature, in signature order; `-` is no Reading.
pub(super) fn readings_of(signature: &str) -> Vec<Vec<&str>> {
    if signature == "-" {
        return Vec::new();
    }
    signature
        .split(';')
        .map(|reading| {
            let morphs = reading
                .split_once('|')
                .map_or(reading, |(morphs, _)| morphs);
            morphs.split('+').filter(|t| !t.is_empty()).collect()
        })
        .collect()
}

/// `(added, missing)`: tokens `reading` has more of than `first`, then tokens it has fewer of; repeats count.
pub(super) fn difference<'a>(
    first: &[&'a str],
    reading: &[&'a str],
) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut balance: BTreeMap<&str, i64> = BTreeMap::new();
    for token in reading {
        *balance.entry(token).or_default() += 1;
    }
    for token in first {
        *balance.entry(token).or_default() -= 1;
    }
    let mut added = Vec::new();
    let mut missing = Vec::new();
    for (token, count) in balance {
        let side = if count > 0 { &mut added } else { &mut missing };
        for _ in 0..count.abs() {
            side.push(token);
        }
    }
    (added, missing)
}

fn shape(resolver: &Resolver, reading: &[&str], guessed: bool) -> String {
    if reading.is_empty() {
        return "-".to_string();
    }
    reading
        .iter()
        .map(|t| resolver.kind(t, guessed).as_str())
        .collect::<Vec<_>>()
        .join("+")
}

fn reading_json(
    resolver: &Resolver,
    first: Option<&[&str]>,
    reading: &[&str],
    guessed: bool,
) -> serde_json::Value {
    let morphs: Vec<_> = reading
        .iter()
        .map(|token| {
            serde_json::json!({
                "morph": token,
                "kind": resolver.kind(token, guessed).as_str(),
                "object": resolver.by_key.get(*token).map(|(_, key)| key),
            })
        })
        .collect();
    let mut out = serde_json::json!({"shape": shape(resolver, reading, guessed), "morphs": morphs});
    if let Some(first) = first {
        let (added, missing) = difference(first, reading);
        out["sameAsFirst"] = (added.is_empty() && missing.is_empty()).into();
        out["added"] = added.into();
        out["missing"] = missing.into();
    }
    out
}

/// The facts for the `ok` rows of a batch TSV: Reading shapes over all words, and every Reading of the first `limit` words that have several.
pub(super) struct Facts {
    /// Shape (kinds joined by `+`, `-` for a Reading with no morphs) to the number of Readings with it.
    pub(super) shapes: BTreeMap<String, usize>,
    /// Words with at least two Readings, listed or not.
    pub(super) multi_reading_words: usize,
    pub(super) words: Vec<serde_json::Value>,
}

pub(super) fn facts(text: &str, resolver: &Resolver, limit: usize) -> Facts {
    let mut out = Facts {
        shapes: BTreeMap::new(),
        multi_reading_words: 0,
        words: Vec::new(),
    };
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 5 || fields[3] != "ok" {
            continue;
        }
        // The `guessed` column exists only under `--guess`; any other field at index 5 is not it.
        let guessed = fields.get(5) == Some(&"true");
        let readings = readings_of(fields[4]);
        for reading in &readings {
            *out.shapes
                .entry(shape(resolver, reading, guessed))
                .or_default() += 1;
        }
        if readings.len() < 2 {
            continue;
        }
        out.multi_reading_words += 1;
        if out.words.len() < limit {
            let listed: Vec<_> = readings
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    reading_json(resolver, (i > 0).then_some(&readings[0][..]), r, guessed)
                })
                .collect();
            out.words.push(serde_json::json!({
                "index": fields[0].parse::<u64>().ok(),
                "word": fields[1],
                "readings": listed,
            }));
        }
    }
    out
}
