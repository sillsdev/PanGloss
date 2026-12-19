//! Syntactic feature definitions and lookup helpers on [`SynFeatureSystem`].

use crate::syn_pos::SynFeatureSystem;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SynFeature {
    pub xml_id: String,
    pub name: String,
    pub kind: SynFeatureKind,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum SynFeatureKind {
    /// Symbols as `(xml_id, name)` in declaration order; `default_symbol` is the index of the `defaultSymbol` attribute's symbol, if declared.
    Symbolic {
        symbols: Vec<(String, String)>,
        default_symbol: Option<u32>,
    },
    Complex,
}

impl SynFeatureSystem {
    /// Resolve a feature by XML id.
    pub fn feature_by_xml_id(&self, xml_id: &str) -> Option<pg_featstruct::FeatId> {
        self.features
            .iter()
            .position(|f| f.xml_id == xml_id)
            .map(|i| pg_featstruct::FeatId(i as u16))
    }

    /// Resolve a symbol of `feat` by XML id → its bit index.
    pub fn symbol_index(&self, feat: pg_featstruct::FeatId, symbol_xml_id: &str) -> Option<u32> {
        match &self.features.get(feat.0 as usize)?.kind {
            SynFeatureKind::Symbolic { symbols, .. } => symbols
                .iter()
                .position(|(id, _)| id == symbol_xml_id)
                .map(|i| i as u32),
            SynFeatureKind::Complex => None,
        }
    }

    /// The full-domain bitmask for `feat` (`pg_featstruct::full_mask(symbol count)`), i.e. every
    /// bit `pg_featstruct::ops::add` needs to detect a symbolic value that now allows every
    /// declared symbol (`SymbolicFeatureValue.HasAllSet`, `SymbolicFeatureValue.cs:134-137`) and
    /// so must be deleted rather than kept (`FeatureStruct.cs:499-500`). `Complex` features have
    /// no symbol domain of their own (their "all instantiated" test is nested-struct emptiness,
    /// not a bitmask), so they report `0`, which is never consulted by `add` for a `Complex`
    /// value.
    pub fn mask(&self, feat: pg_featstruct::FeatId) -> u64 {
        match &self.features[feat.0 as usize].kind {
            SynFeatureKind::Symbolic { symbols, .. } => {
                pg_featstruct::full_mask(symbols.len() as u32)
            }
            SynFeatureKind::Complex => 0,
        }
    }
}
