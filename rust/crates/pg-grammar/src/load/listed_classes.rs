//! What a `SegmentNaturalClass` matches, read from HC XML.

use hashbrown::HashMap;

use super::Node;
use crate::chardef::{CharDefId, CharDefKind};
use crate::model::{NaturalClassKind, TableId};
use crate::GrammarPhonology;

/// C# gives a segment a `StrRep` only when the grammar has no phonological features, so only there does a segment list still say which sounds it listed; elsewhere the class is what its members share.
pub(super) fn kind(
    class: &Node,
    listed: Vec<CharDefId>,
    chardefs: &HashMap<String, (TableId, CharDefId)>,
    phon: &GrammarPhonology,
) -> NaturalClassKind {
    let members: Vec<_> = class
        .elems("Segment")
        .filter_map(|se| chardefs.get(se.attr("segment").unwrap_or("")))
        .map(|&(table, id)| phon.tables()[table.0 as usize].get(id))
        .collect();
    let segments_only = members.iter().all(|m| m.kind() == CharDefKind::Segment);
    if phon.feature_system().is_empty() || members.is_empty() || !segments_only {
        NaturalClassKind::Segments(listed)
    } else {
        pg_grammar_model::membership::shared_features(listed, &members, phon.feature_system())
    }
}
