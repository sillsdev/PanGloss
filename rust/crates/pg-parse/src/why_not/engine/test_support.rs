//! Fixtures the engine's unit tests share: a grammar loader, id lookups by key and an empty word.

use super::*;
use pg_grammar_model::model::StratumId;
use pg_shape::ShapeBuilder;

pub(super) fn word() -> Word {
    Word::new(ShapeBuilder::new().finish(), StratumId(0))
}

pub(super) fn load(name: &str) -> Grammar {
    let path = format!(
        "{}/../pg-parse/tests/data/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    pg_grammar::load(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub(super) fn entry(g: &Grammar, key: &str) -> usize {
    g.entries
        .iter()
        .position(|e| g.morphemes[e.morpheme.0 as usize].xml_key == key)
        .unwrap()
}

pub(super) fn rule_morpheme(g: &Grammar, key: &str) -> MorphemeId {
    MorphemeId(g.morphemes.iter().position(|m| m.xml_key == key).unwrap() as u32)
}

pub(super) fn rule_allomorph(g: &Grammar, key: &str) -> AllomorphId {
    let want = rule_morpheme(g, key);
    (0..g.allomorph_owners.len() as u32)
        .map(AllomorphId)
        .find(|&a| {
            matches!(g.allomorph_owners[a.0 as usize], AllomorphOwner::Affix(..))
                && super::super::allomorph_morpheme(g, a) == Some(want)
        })
        .unwrap()
}
