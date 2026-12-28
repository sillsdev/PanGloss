//! `motif.query.v2` subset validation and resolution for `queryWords`.
//!
//! Resolves `entry:`, `entry:ID:MSA`, `msa:`, `form:`, bare GUID, `root.class:`, and bare
//! class/gloss tokens against the compiled [`Grammar`] and live supplied lexicon snapshot.

use std::collections::{BTreeSet, HashMap, HashSet};

use pg_featstruct::FeatureValue;
#[cfg(not(target_arch = "wasm32"))]
use pg_foma::cascade_intersect::query::{QueryObject, QuerySpec, KIND_AFFIX, KIND_ROOT};
use pg_grammar::catalog::{CatalogEntry, CatalogMsaKind};
use pg_grammar::model::{
    AllomorphId, AllomorphOwner, Grammar, LexEntryDef, MorphRuleDef, MorphemeId,
};
use pg_lexicon::{ClassCatalog, EntryAuthority, SuppliedEntry, ValidationState};
use pg_snapshot::FwClass;
use serde::Serialize;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use crate::envelope::{ErrorBody, ErrorCode};
use crate::morpheme_index::{verdict_uses_any_in_set, MorphemeKeySet};
use crate::ops::lexicon_supplied_roots::expand_pos_class_ids;
use crate::verdict::WordVerdict;

const QUERY_VERSION: &str = "motif.query.v2";
const QUERY_FROM: &str = "wordforms";
pub(crate) const UNKNOWN_ID_REASON: &str = "mark.unknown-id";
const DEFERRED_ENVELOPE_FIELDS: &[&str] = &["limit", "side", "group", "score", "fold"];

/// Classification of one resolved query member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum QueryMemberKind {
    Entry,
    EntryMsa,
    Msa,
    Form,
    Guid,
    Category,
    Class,
}

/// Resolution outcome for one query member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum QueryMemberState {
    Followed,
    Absent,
}

/// Per-member resolution counts returned inside `queryStatus.members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QueryMemberStatus {
    pub token: String,
    pub kind: QueryMemberKind,
    pub status: QueryMemberState,
    pub entries: u64,
    pub msas: u64,
    pub supplied_entries: u64,
}

/// Summary status of the resolved query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QueryStatus {
    pub state: QueryMemberState,
    pub members: Vec<QueryMemberStatus>,
}

/// Pre-resolved target sets built once per `queryWords` request.
pub(crate) struct ResolvedTargets {
    pub(crate) status: QueryStatus,
    /// Keys whose presence on any finished non-guessed morph satisfies the query unconditionally.
    pub(crate) unconditional_keys: MorphemeKeySet,
    /// Exact `AllomorphId`s matched by `form:` (or bare GUID form) clauses.
    pub(crate) form_allomorphs: HashSet<u32>,
    /// Union of `unconditional_keys` and owning morphemes of `form_allomorphs`, for index lookup.
    pub(crate) all_keys: MorphemeKeySet,
    /// Deduplicated `screen` `QuerySpec` (superset when `form:` or `entry:ID:MSA` narrows further).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) screen_specs: Vec<QuerySpec>,
}

impl ResolvedTargets {
    pub(crate) fn is_absent(&self) -> bool {
        self.all_keys.is_empty() && self.form_allomorphs.is_empty()
    }

    pub(crate) fn has_form_filter(&self) -> bool {
        !self.form_allomorphs.is_empty()
    }

    /// Evaluates whether a `WordVerdict` (finished or stopped with partial analyses) matches.
    pub(crate) fn verdict_matches(&self, verdict: &WordVerdict) -> bool {
        if verdict.guessed || verdict.invalid_shape || verdict.structured.is_empty() {
            return false;
        }
        if !verdict.stopped() {
            if verdict_uses_any_in_set(verdict, &self.unconditional_keys) {
                return true;
            }
            return self.verdict_uses_form_allomorph(verdict);
        }
        self.partial_verdict_matches(verdict)
    }

    fn verdict_uses_form_allomorph(&self, verdict: &WordVerdict) -> bool {
        if self.form_allomorphs.is_empty() {
            return false;
        }
        for analysis in &verdict.structured {
            if analysis.guessed {
                continue;
            }
            if analysis
                .morph_occurrences
                .iter()
                .any(|occ| self.form_allomorphs.contains(&occ.allomorph_id))
            {
                return true;
            }
        }
        false
    }

    fn partial_verdict_matches(&self, verdict: &WordVerdict) -> bool {
        for analysis in &verdict.structured {
            if analysis.guessed {
                continue;
            }
            if !self.unconditional_keys.is_empty() {
                for &id in &analysis.morpheme_ids {
                    if id != MorphemeId::GUESSED.0 && self.unconditional_keys.contains_grammar(id) {
                        return true;
                    }
                }
                for occ in &analysis.morph_occurrences {
                    if occ.morpheme_id != MorphemeId::GUESSED.0
                        && self.unconditional_keys.contains_grammar(occ.morpheme_id)
                    {
                        return true;
                    }
                }
                match &analysis.provenance {
                    pg_parse::AnalysisProvenance::Supplied { entry_id }
                    | pg_parse::AnalysisProvenance::SuppliedOverride { entry_id, .. }
                        if self.unconditional_keys.contains_supplied(entry_id.as_str()) =>
                    {
                        return true;
                    }
                    _ => {}
                }
                if let Some(root) = &analysis.supplied_root {
                    if self
                        .unconditional_keys
                        .contains_supplied(root.entry_id.as_str())
                    {
                        return true;
                    }
                }
                for root in analysis.morpheme_roots.iter().flatten() {
                    if self
                        .unconditional_keys
                        .contains_supplied(root.entry_id.as_str())
                    {
                        return true;
                    }
                }
            }
            if !self.form_allomorphs.is_empty()
                && analysis
                    .morph_occurrences
                    .iter()
                    .any(|occ| self.form_allomorphs.contains(&occ.allomorph_id))
            {
                return true;
            }
        }
        false
    }
}

/// Validates and resolves a `motif.query.v2` `where` clause against `grammar` and `supplied_entries`.
pub(crate) fn resolve_query(
    query: &Value,
    grammar: &Grammar,
    supplied_entries: &[SuppliedEntry],
    supplied_catalog: Option<&ClassCatalog>,
) -> Result<ResolvedTargets, ErrorBody> {
    let tokens = parse_query_tokens(query)?;
    let mut resolver = Resolver::new(grammar, supplied_entries, supplied_catalog);
    let mut members = Vec::with_capacity(tokens.len());
    for token in tokens {
        members.push(resolver.resolve_token(&token)?);
    }
    let state = if members
        .iter()
        .any(|m| m.status == QueryMemberState::Followed)
    {
        QueryMemberState::Followed
    } else {
        QueryMemberState::Absent
    };
    let mut all_keys = resolver.unconditional_keys.clone();
    all_keys.extend_from(&resolver.form_owner_keys);
    #[cfg(not(target_arch = "wasm32"))]
    let screen_specs = build_screen_specs(grammar, &resolver.index, &all_keys);
    Ok(ResolvedTargets {
        status: QueryStatus { state, members },
        unconditional_keys: resolver.unconditional_keys,
        form_allomorphs: resolver.form_allomorphs,
        all_keys,
        #[cfg(not(target_arch = "wasm32"))]
        screen_specs,
    })
}

/// Parses and validates the `motif.query.v2` envelope and returns flattened `morph` item strings.
fn parse_query_tokens(query: &Value) -> Result<Vec<String>, ErrorBody> {
    let obj = query
        .as_object()
        .ok_or_else(|| ErrorBody::new(ErrorCode::BadRequest, "\"query\" must be a JSON object"))?;
    match obj.get("version").and_then(Value::as_str) {
        Some(QUERY_VERSION) => {}
        Some(other) => {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("query.version must be \"{QUERY_VERSION}\", got \"{other}\""),
            ));
        }
        None => {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("query.version must be \"{QUERY_VERSION}\""),
            ));
        }
    }
    match obj.get("from").and_then(Value::as_str) {
        Some(QUERY_FROM) => {}
        Some(other) => {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("query.from must be \"{QUERY_FROM}\", got \"{other}\""),
            ));
        }
        None => {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("query.from must be \"{QUERY_FROM}\""),
            ));
        }
    }
    for key in obj.keys() {
        if matches!(key.as_str(), "version" | "from" | "where") {
            continue;
        }
        if DEFERRED_ENVELOPE_FIELDS.contains(&key.as_str()) {
            return Err(ErrorBody::new(
                ErrorCode::UnsupportedQuery,
                format!("queryWords does not support query field \"{key}\" in v1"),
            ));
        }
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!("unknown field \"query.{key}\""),
        ));
    }
    let where_node = obj
        .get("where")
        .ok_or_else(|| ErrorBody::new(ErrorCode::BadRequest, "\"query.where\" is required"))?;
    let mut tokens = Vec::new();
    collect_where_tokens(where_node, &mut tokens)?;
    if tokens.is_empty() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "\"query.where\" must contain at least one morph item",
        ));
    }
    Ok(tokens)
}

fn collect_where_tokens(node: &Value, out: &mut Vec<String>) -> Result<(), ErrorBody> {
    let obj = node.as_object().ok_or_else(|| {
        ErrorBody::new(
            ErrorCode::BadRequest,
            "\"query.where\" nodes must be JSON objects",
        )
    })?;
    if obj.len() != 1 {
        let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        return Err(ErrorBody::new(
            ErrorCode::UnsupportedQuery,
            format!(
                "query.where node must be {{\"morph\": ...}} or {{\"or\": [...]}}, got keys {keys:?}"
            ),
        ));
    }
    let (key, val) = obj.iter().next().expect("checked len == 1");
    match key.as_str() {
        "morph" => {
            let item = val.as_str().ok_or_else(|| {
                ErrorBody::new(
                    ErrorCode::BadRequest,
                    "\"query.where.morph\" must be a non-empty string",
                )
            })?;
            let trimmed = item.trim();
            if trimmed.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    "\"query.where.morph\" must not be empty",
                ));
            }
            out.push(trimmed.to_string());
            Ok(())
        }
        "or" => {
            let items = val.as_array().ok_or_else(|| {
                ErrorBody::new(
                    ErrorCode::BadRequest,
                    "\"query.where.or\" must be a non-empty array",
                )
            })?;
            if items.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    "\"query.where.or\" must not be empty",
                ));
            }
            for item in items {
                collect_where_tokens(item, out)?;
            }
            Ok(())
        }
        other => Err(ErrorBody::new(
            ErrorCode::UnsupportedQuery,
            format!(
                "queryWords does not support query operator \"{other}\"; supported operators are \"morph\" and \"or\""
            ),
        )),
    }
}

fn fold_key(text: &str) -> String {
    let lower: String = text.trim().nfc().flat_map(char::to_lowercase).collect();
    lower.nfc().collect()
}

fn is_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        match idx {
            8 | 13 | 18 | 23 => {
                if b != b'-' {
                    return false;
                }
            }
            _ => {
                if !b.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

fn entry_key(entry: &LexEntryDef) -> &str {
    entry.source_guid.as_deref().unwrap_or(&entry.authored_id)
}

fn unknown_id_error(token: &str, detail: String) -> ErrorBody {
    ErrorBody::new(ErrorCode::QueryRefused, detail)
        .with_field("reason", UNKNOWN_ID_REASON)
        .with_field("token", token)
}

fn is_pgl_prefix(id: &str) -> bool {
    id.len() >= 4 && id[..4].eq_ignore_ascii_case("pgl_")
}

/// Linear-time indexes built once per request over `Grammar` to eliminate `O(N^2)` resolution.
struct GrammarIndex<'a> {
    rep_msa_ci: HashMap<String, String>,
    morphemes_by_owner: HashMap<String, Vec<u32>>,
    morphemes_by_msa: HashMap<String, Vec<u32>>,
    morphemes_by_infl_type: HashMap<String, Vec<u32>>,
    morphemes_by_xml_key: HashMap<String, Vec<u32>>,
    entries_by_id_ci: HashMap<String, Vec<usize>>,
    entry_by_morpheme: HashMap<u32, usize>,
    root_morphemes: HashSet<u32>,
    affix_rule_morphemes: HashSet<u32>,
    catalog_entries_ci: HashMap<String, &'a CatalogEntry>,
    mpr_entries: HashMap<usize, Vec<u32>>,
    mpr_affixes: HashMap<usize, Vec<u32>>,
}

impl<'a> GrammarIndex<'a> {
    fn build(grammar: &'a Grammar) -> Self {
        let rep_msa_ci: HashMap<String, String> = grammar
            .representative_msas
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.to_ascii_lowercase()))
            .collect();
        let canonical = |msa: &str| -> String {
            let lower = msa.to_ascii_lowercase();
            rep_msa_ci.get(&lower).cloned().unwrap_or(lower)
        };

        let mut morphemes_by_owner: HashMap<String, Vec<u32>> = HashMap::new();
        let mut morphemes_by_msa: HashMap<String, Vec<u32>> = HashMap::new();
        let mut morphemes_by_infl_type: HashMap<String, Vec<u32>> = HashMap::new();
        let mut morphemes_by_xml_key: HashMap<String, Vec<u32>> = HashMap::new();
        for (idx, info) in grammar.morphemes.iter().enumerate() {
            let m = idx as u32;
            if let Some(owner) = &info.owner {
                morphemes_by_owner
                    .entry(owner.entry_guid.to_ascii_lowercase())
                    .or_default()
                    .push(m);
            }
            if let Some(msa) = info.source_msa_guid.as_deref() {
                morphemes_by_msa.entry(canonical(msa)).or_default().push(m);
            }
            if let Some(infl) = info.source_infl_type_guid.as_deref() {
                morphemes_by_infl_type
                    .entry(infl.to_ascii_lowercase())
                    .or_default()
                    .push(m);
            }
            if !info.xml_key.is_empty() {
                morphemes_by_xml_key
                    .entry(info.xml_key.to_ascii_lowercase())
                    .or_default()
                    .push(m);
            }
        }

        let mut entries_by_id_ci: HashMap<String, Vec<usize>> = HashMap::new();
        let mut entry_by_morpheme: HashMap<u32, usize> = HashMap::new();
        let mut root_morphemes: HashSet<u32> = HashSet::new();
        let mut mpr_entries: HashMap<usize, Vec<u32>> = HashMap::new();
        for (idx, entry) in grammar.entries.iter().enumerate() {
            entry_by_morpheme.entry(entry.morpheme.0).or_insert(idx);
            if let Some(guid) = entry.source_guid.as_deref() {
                entries_by_id_ci
                    .entry(guid.to_ascii_lowercase())
                    .or_default()
                    .push(idx);
            }
            let auth_lower = entry.authored_id.to_ascii_lowercase();
            let dup = entry
                .source_guid
                .as_deref()
                .is_some_and(|g| g.eq_ignore_ascii_case(&entry.authored_id));
            if !dup {
                entries_by_id_ci.entry(auth_lower).or_default().push(idx);
            }
            if entry.is_root_morph() {
                root_morphemes.insert(entry.morpheme.0);
            }
            for mpr_id in entry.mpr.iter() {
                mpr_entries
                    .entry(mpr_id.0 as usize)
                    .or_default()
                    .push(entry.morpheme.0);
            }
        }

        let mut affix_rule_morphemes: HashSet<u32> = HashSet::new();
        let mut mpr_affixes: HashMap<usize, Vec<u32>> = HashMap::new();
        for rule in &grammar.mrules {
            if let Some(m) = rule.morpheme() {
                affix_rule_morphemes.insert(m.0);
            }
            if let MorphRuleDef::AffixProcess(affix) = rule {
                let m = affix.morpheme.0;
                for sub in &affix.allomorphs {
                    for id in sub.required_mpr.iter().chain(sub.out_mpr.iter()) {
                        mpr_affixes.entry(id.0 as usize).or_default().push(m);
                    }
                }
            }
        }

        let catalog_entries_ci: HashMap<String, &'a CatalogEntry> = grammar
            .lexicon_catalog
            .as_ref()
            .map(|cat| {
                cat.entries
                    .iter()
                    .map(|(k, v)| (k.to_ascii_lowercase(), v))
                    .collect()
            })
            .unwrap_or_default();

        Self {
            rep_msa_ci,
            morphemes_by_owner,
            morphemes_by_msa,
            morphemes_by_infl_type,
            morphemes_by_xml_key,
            entries_by_id_ci,
            entry_by_morpheme,
            root_morphemes,
            affix_rule_morphemes,
            catalog_entries_ci,
            mpr_entries,
            mpr_affixes,
        }
    }

    fn canonical_msa(&self, msa_guid: &str) -> String {
        let lower = msa_guid.to_ascii_lowercase();
        self.rep_msa_ci.get(&lower).cloned().unwrap_or(lower)
    }

    fn catalog_entry(&self, entry_guid: &str) -> Option<&'a CatalogEntry> {
        self.catalog_entries_ci
            .get(&entry_guid.to_ascii_lowercase())
            .copied()
    }
}

struct Resolver<'a> {
    grammar: &'a Grammar,
    index: GrammarIndex<'a>,
    supplied_entries: &'a [SuppliedEntry],
    supplied_catalog: Option<&'a ClassCatalog>,
    unconditional_keys: MorphemeKeySet,
    form_owner_keys: MorphemeKeySet,
    form_allomorphs: HashSet<u32>,
}

impl<'a> Resolver<'a> {
    fn new(
        grammar: &'a Grammar,
        supplied_entries: &'a [SuppliedEntry],
        supplied_catalog: Option<&'a ClassCatalog>,
    ) -> Self {
        Self {
            grammar,
            index: GrammarIndex::build(grammar),
            supplied_entries,
            supplied_catalog,
            unconditional_keys: MorphemeKeySet::new(),
            form_owner_keys: MorphemeKeySet::new(),
            form_allomorphs: HashSet::new(),
        }
    }

    fn morpheme_matches_pos(
        &self,
        morpheme_id: u32,
        allowed_pos: &BTreeSet<String>,
        entry: &LexEntryDef,
    ) -> bool {
        let info = &self.grammar.morphemes[morpheme_id as usize];
        if let (Some(owner), Some(msa_guid)) =
            (info.owner.as_ref(), info.source_msa_guid.as_deref())
        {
            if let Some(cat_entry) = self.index.catalog_entry(&owner.entry_guid) {
                let target_msa = self.index.canonical_msa(msa_guid);
                if let Some(msa) = cat_entry
                    .msas
                    .iter()
                    .find(|m| self.index.canonical_msa(&m.id) == target_msa)
                {
                    return msa
                        .part_of_speech
                        .as_deref()
                        .is_some_and(|pos| allowed_pos.contains(&fold_key(pos)));
                }
            }
        }
        let fs = self.grammar.fs_interner.get(entry.syn_fs);
        let Some(FeatureValue::Symbolic(bits)) = fs.get(self.grammar.syn_features.pos) else {
            return false;
        };
        let pos_info = self.grammar.syn_features.pos_info();
        if !pos_info.is_empty() {
            return pos_info.iter().any(|p| {
                bits.get(p.bit)
                    && (allowed_pos.contains(&fold_key(&p.id))
                        || p.guid
                            .as_deref()
                            .is_some_and(|g| allowed_pos.contains(&fold_key(g))))
            });
        }
        self.grammar
            .syn_features
            .features
            .get(self.grammar.syn_features.pos.0 as usize)
            .and_then(|f| match &f.kind {
                pg_grammar::model::SynFeatureKind::Symbolic { symbols, .. } => {
                    Some(symbols.as_slice())
                }
                _ => None,
            })
            .is_some_and(|symbols| {
                symbols.iter().enumerate().any(|(bit, (id, _))| {
                    bits.get(bit as u32) && allowed_pos.contains(&fold_key(id))
                })
            })
    }

    fn resolve_token(&mut self, token: &str) -> Result<QueryMemberStatus, ErrorBody> {
        if let Some(rest) = token.strip_prefix("entry:") {
            if let Some((entry_id, msa_id)) = rest.split_once(':') {
                let entry_id = entry_id.trim();
                let msa_id = msa_id.trim();
                if entry_id.is_empty() || msa_id.is_empty() || msa_id.contains(':') {
                    return Err(ErrorBody::new(
                        ErrorCode::BadRequest,
                        format!("invalid entry:ID:MSA item \"{token}\""),
                    ));
                }
                return self.resolve_entry_msa(token, entry_id, msa_id);
            }
            let entry_id = rest.trim();
            if entry_id.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("empty entry id in \"{token}\""),
                ));
            }
            return self.resolve_entry(token, entry_id);
        }
        if let Some(msa_id) = token.strip_prefix("msa:") {
            let msa_id = msa_id.trim();
            if msa_id.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("empty msa id in \"{token}\""),
                ));
            }
            return self.resolve_msa(token, msa_id);
        }
        if let Some(form_id) = token.strip_prefix("form:") {
            let form_id = form_id.trim();
            if form_id.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("empty form id in \"{token}\""),
                ));
            }
            return self.resolve_form(token, form_id);
        }
        if let Some(category) = token.strip_prefix("root.class:") {
            let category = category.trim();
            if category.is_empty() {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    format!("empty category in \"{token}\""),
                ));
            }
            return Ok(self.resolve_category(category));
        }
        if token.contains(':') {
            return Err(ErrorBody::new(
                ErrorCode::UnsupportedQuery,
                format!(
                    "queryWords does not support morph item \"{token}\"; supported items are entry:, entry:ID:MSA, msa:, form:, bare GUID, root.class:, and class/gloss tokens"
                ),
            ));
        }
        if is_guid(token) {
            return self.resolve_bare_guid(token);
        }
        Ok(self.resolve_class_or_gloss(token))
    }

    fn resolve_entry(&mut self, token: &str, id: &str) -> Result<QueryMemberStatus, ErrorBody> {
        if let Some(sup) = self
            .supplied_entries
            .iter()
            .find(|e| e.id.as_str().eq_ignore_ascii_case(id))
        {
            return match &sup.state {
                ValidationState::Active => {
                    self.unconditional_keys.insert_supplied(sup.id.as_str());
                    Ok(QueryMemberStatus {
                        token: token.to_string(),
                        kind: QueryMemberKind::Entry,
                        status: QueryMemberState::Followed,
                        entries: 0,
                        msas: 0,
                        supplied_entries: 1,
                    })
                }
                ValidationState::Superseded { official_entry_id } => {
                    let (msas, overrides) = self.collect_official_entry(official_entry_id);
                    let status = if msas > 0 || overrides > 0 {
                        QueryMemberState::Followed
                    } else {
                        QueryMemberState::Absent
                    };
                    Ok(QueryMemberStatus {
                        token: token.to_string(),
                        kind: QueryMemberKind::Entry,
                        status,
                        entries: u64::from(msas > 0),
                        msas: msas as u64,
                        supplied_entries: overrides as u64,
                    })
                }
                ValidationState::Inactive { .. } => Ok(QueryMemberStatus {
                    token: token.to_string(),
                    kind: QueryMemberKind::Entry,
                    status: QueryMemberState::Absent,
                    entries: 0,
                    msas: 0,
                    supplied_entries: 0,
                }),
            };
        }

        if is_pgl_prefix(id) {
            return Err(unknown_id_error(
                token,
                format!("unknown supplied entry id \"{id}\""),
            ));
        }

        let (msas, overrides) = self.collect_official_entry(id);
        if msas == 0 && overrides == 0 {
            return Err(unknown_id_error(
                token,
                format!("unknown entry id \"{id}\""),
            ));
        }
        Ok(QueryMemberStatus {
            token: token.to_string(),
            kind: QueryMemberKind::Entry,
            status: QueryMemberState::Followed,
            entries: u64::from(msas > 0),
            msas: msas as u64,
            supplied_entries: overrides as u64,
        })
    }

    fn collect_official_entry(&mut self, id: &str) -> (usize, usize) {
        let lower = id.to_ascii_lowercase();
        let mut msas = HashSet::new();
        if let Some(owned) = self.index.morphemes_by_owner.get(&lower) {
            for &m in owned {
                self.unconditional_keys.insert_grammar(m);
                msas.insert(m);
            }
        }
        if let Some(entries) = self.index.entries_by_id_ci.get(&lower) {
            for &entry_idx in entries {
                let m = self.grammar.entries[entry_idx].morpheme.0;
                self.unconditional_keys.insert_grammar(m);
                msas.insert(m);
            }
        }
        let mut overrides = 0usize;
        for sup in self.supplied_entries {
            if !matches!(sup.state, ValidationState::Active) {
                continue;
            }
            if let EntryAuthority::SuppliedOverride {
                official_entry_id, ..
            } = &sup.authority
            {
                if official_entry_id.eq_ignore_ascii_case(id) {
                    self.unconditional_keys.insert_supplied(sup.id.as_str());
                    overrides += 1;
                }
            }
        }
        (msas.len(), overrides)
    }

    fn resolve_entry_msa(
        &mut self,
        token: &str,
        entry_id: &str,
        msa_id: &str,
    ) -> Result<QueryMemberStatus, ErrorBody> {
        let entry_lower = entry_id.to_ascii_lowercase();
        let target_msa = self.index.canonical_msa(msa_id);
        let mut candidate_morphemes: HashSet<u32> = HashSet::new();
        if let Some(owned) = self.index.morphemes_by_owner.get(&entry_lower) {
            candidate_morphemes.extend(owned.iter().copied());
        }
        if let Some(entries) = self.index.entries_by_id_ci.get(&entry_lower) {
            for &entry_idx in entries {
                candidate_morphemes.insert(self.grammar.entries[entry_idx].morpheme.0);
            }
        }
        let matched_entry = !candidate_morphemes.is_empty();
        let mut matched_msas = HashSet::new();
        for m in candidate_morphemes {
            if self.grammar.morphemes[m as usize]
                .source_msa_guid
                .as_deref()
                .is_some_and(|g| self.index.canonical_msa(g) == target_msa)
            {
                self.unconditional_keys.insert_grammar(m);
                matched_msas.insert(m);
            }
        }
        if matched_msas.is_empty() {
            let msg = if matched_entry {
                format!("MSA \"{msa_id}\" does not belong to entry \"{entry_id}\"")
            } else {
                format!("unknown entry id \"{entry_id}\"")
            };
            return Err(unknown_id_error(token, msg));
        }
        Ok(QueryMemberStatus {
            token: token.to_string(),
            kind: QueryMemberKind::EntryMsa,
            status: QueryMemberState::Followed,
            entries: 1,
            msas: matched_msas.len() as u64,
            supplied_entries: 0,
        })
    }

    fn resolve_msa(&mut self, token: &str, msa_id: &str) -> Result<QueryMemberStatus, ErrorBody> {
        let target_msa = self.index.canonical_msa(msa_id);
        let lower = msa_id.to_ascii_lowercase();
        let mut matched: HashSet<u32> = HashSet::new();
        if let Some(ms) = self.index.morphemes_by_msa.get(&target_msa) {
            matched.extend(ms.iter().copied());
        }
        if let Some(ms) = self.index.morphemes_by_infl_type.get(&lower) {
            matched.extend(ms.iter().copied());
        }
        if matched.is_empty() {
            if let Some(ms) = self.index.morphemes_by_xml_key.get(&lower) {
                matched.extend(ms.iter().copied());
            }
        }
        if matched.is_empty() {
            return Err(unknown_id_error(
                token,
                format!("unknown msa id \"{msa_id}\""),
            ));
        }
        let mut matched_entries = HashSet::new();
        for &m in &matched {
            self.unconditional_keys.insert_grammar(m);
            if let Some(owner) = &self.grammar.morphemes[m as usize].owner {
                matched_entries.insert(owner.entry_guid.to_ascii_lowercase());
            } else {
                matched_entries.insert(format!("morph:{m}"));
            }
        }
        Ok(QueryMemberStatus {
            token: token.to_string(),
            kind: QueryMemberKind::Msa,
            status: QueryMemberState::Followed,
            entries: matched_entries.len() as u64,
            msas: matched.len() as u64,
            supplied_entries: 0,
        })
    }

    fn collect_form_matches(&mut self, form_id: &str) -> (HashSet<String>, usize) {
        let mut entries = HashSet::new();
        let mut matched_allomorphs = 0usize;
        for (idx, source) in self.grammar.allomorph_sources.iter().enumerate() {
            let by_guid = source
                .form_guids
                .iter()
                .flatten()
                .any(|g| g.eq_ignore_ascii_case(form_id));
            let by_xml = !by_guid
                && self
                    .grammar
                    .allomorph_xml_key(AllomorphId(idx as u32))
                    .is_some_and(|k| k.eq_ignore_ascii_case(form_id));
            if !by_guid && !by_xml {
                continue;
            }
            self.form_allomorphs.insert(idx as u32);
            matched_allomorphs += 1;
            if let Some(owner) = self.grammar.allomorph_owners.get(idx) {
                let morpheme = match *owner {
                    AllomorphOwner::Root(entry_id, _) => {
                        let entry = &self.grammar.entries[entry_id.0 as usize];
                        entries.insert(entry_key(entry).to_ascii_lowercase());
                        entry.morpheme.0
                    }
                    AllomorphOwner::Affix(rule_id, _) => {
                        let m = self.grammar.mrules[rule_id.0 as usize]
                            .morpheme()
                            .map(|id| id.0);
                        if let Some(mid) = m {
                            entries.insert(format!("morph:{mid}"));
                        }
                        match m {
                            Some(mid) => mid,
                            None => continue,
                        }
                    }
                };
                self.form_owner_keys.insert_grammar(morpheme);
            }
        }
        (entries, matched_allomorphs)
    }

    fn resolve_form(&mut self, token: &str, form_id: &str) -> Result<QueryMemberStatus, ErrorBody> {
        let (entries, matched) = self.collect_form_matches(form_id);
        if matched == 0 {
            return Err(unknown_id_error(
                token,
                format!("unknown form id \"{form_id}\""),
            ));
        }
        Ok(QueryMemberStatus {
            token: token.to_string(),
            kind: QueryMemberKind::Form,
            status: QueryMemberState::Followed,
            entries: entries.len() as u64,
            msas: matched as u64,
            supplied_entries: 0,
        })
    }

    fn resolve_bare_guid(&mut self, guid: &str) -> Result<QueryMemberStatus, ErrorBody> {
        let lower = guid.to_ascii_lowercase();
        let target_msa = self.index.canonical_msa(guid);
        let mut matched_m: HashSet<u32> = HashSet::new();
        if let Some(ms) = self.index.morphemes_by_owner.get(&lower) {
            matched_m.extend(ms.iter().copied());
        }
        if let Some(ms) = self.index.morphemes_by_msa.get(&target_msa) {
            matched_m.extend(ms.iter().copied());
        }
        if let Some(ms) = self.index.morphemes_by_infl_type.get(&lower) {
            matched_m.extend(ms.iter().copied());
        }
        if let Some(entries) = self.index.entries_by_id_ci.get(&lower) {
            for &entry_idx in entries {
                matched_m.insert(self.grammar.entries[entry_idx].morpheme.0);
            }
        }
        let mut entry_keys = HashSet::new();
        for &m in &matched_m {
            self.unconditional_keys.insert_grammar(m);
            if let Some(owner) = &self.grammar.morphemes[m as usize].owner {
                entry_keys.insert(owner.entry_guid.to_ascii_lowercase());
            } else if let Some(&entry_idx) = self.index.entry_by_morpheme.get(&m) {
                entry_keys.insert(entry_key(&self.grammar.entries[entry_idx]).to_ascii_lowercase());
            } else {
                entry_keys.insert(format!("morph:{m}"));
            }
        }
        let mut overrides = 0u64;
        for sup in self.supplied_entries {
            if !matches!(sup.state, ValidationState::Active) {
                continue;
            }
            if let EntryAuthority::SuppliedOverride {
                official_entry_id, ..
            } = &sup.authority
            {
                if official_entry_id.eq_ignore_ascii_case(guid) {
                    self.unconditional_keys.insert_supplied(sup.id.as_str());
                    overrides += 1;
                }
            }
        }
        let (form_entries, form_count) = self.collect_form_matches(guid);
        entry_keys.extend(form_entries);
        if matched_m.is_empty() && overrides == 0 && form_count == 0 {
            return Err(unknown_id_error(guid, format!("unknown guid \"{guid}\"")));
        }
        Ok(QueryMemberStatus {
            token: guid.to_string(),
            kind: QueryMemberKind::Guid,
            status: QueryMemberState::Followed,
            entries: entry_keys.len() as u64,
            msas: matched_m.len() as u64,
            supplied_entries: overrides,
        })
    }

    fn resolve_category(&mut self, category: &str) -> QueryMemberStatus {
        let allowed_pos = expand_pos_class_ids(self.grammar, category);
        if allowed_pos.is_empty() {
            return QueryMemberStatus {
                token: format!("root.class:{category}"),
                kind: QueryMemberKind::Category,
                status: QueryMemberState::Absent,
                entries: 0,
                msas: 0,
                supplied_entries: 0,
            };
        }
        let mut entry_keys = HashSet::new();
        let mut msa_ids = HashSet::new();
        for entry in &self.grammar.entries {
            if !entry.is_root_morph() {
                continue;
            }
            let m = entry.morpheme.0;
            if self.morpheme_matches_pos(m, &allowed_pos, entry) {
                self.unconditional_keys.insert_grammar(m);
                msa_ids.insert(m);
                entry_keys.insert(entry_key(entry).to_ascii_lowercase());
            }
        }
        let mut supplied_count = 0u64;
        if let Some(catalog) = self.supplied_catalog {
            for sup in self.supplied_entries {
                if !matches!(sup.state, ValidationState::Active) {
                    continue;
                }
                let pos_match = sup.signatures.iter().any(|sig_id| {
                    catalog
                        .resolved(sig_id)
                        .and_then(|resolved| resolved.signature.pos.as_ref())
                        .is_some_and(|pos| allowed_pos.contains(&fold_key(&pos.id)))
                });
                if pos_match {
                    self.unconditional_keys.insert_supplied(sup.id.as_str());
                    supplied_count += 1;
                }
            }
        }
        let status = if !msa_ids.is_empty() || supplied_count > 0 {
            QueryMemberState::Followed
        } else {
            QueryMemberState::Absent
        };
        QueryMemberStatus {
            token: format!("root.class:{category}"),
            kind: QueryMemberKind::Category,
            status,
            entries: entry_keys.len() as u64,
            msas: msa_ids.len() as u64,
            supplied_entries: supplied_count,
        }
    }

    fn resolve_class_or_gloss(&mut self, token: &str) -> QueryMemberStatus {
        let needle = fold_key(token);
        let mut entry_keys = HashSet::new();
        let mut msa_ids = HashSet::new();

        // 1. Entry gloss across all non-empty analysis writing systems (Motif MorphSeq.cs:62).
        if let Some(catalog) = &self.grammar.lexicon_catalog {
            for (cat_key, cat_entry) in &catalog.entries {
                let mut matched_msas: HashSet<String> = HashSet::new();
                let mut matched_any_without_msa = false;
                for sense in &cat_entry.senses {
                    let any_ws_hit = sense
                        .gloss
                        .values()
                        .map(|v| v.trim())
                        .filter(|v| !v.is_empty())
                        .any(|gloss| fold_key(gloss) == needle);
                    if any_ws_hit {
                        if let Some(msa_id) = &sense.msa_id {
                            matched_msas.insert(self.index.canonical_msa(msa_id));
                        } else {
                            matched_any_without_msa = true;
                        }
                    }
                }
                if matched_msas.is_empty() && !matched_any_without_msa {
                    continue;
                }
                let cat_lower = cat_key.to_ascii_lowercase();
                if let Some(owned) = self.index.morphemes_by_owner.get(&cat_lower) {
                    for &m in owned {
                        let info = &self.grammar.morphemes[m as usize];
                        let msa_ok = matched_any_without_msa
                            || info.source_msa_guid.as_deref().is_some_and(|g| {
                                matched_msas.contains(&self.index.canonical_msa(g))
                            });
                        if msa_ok {
                            self.unconditional_keys.insert_grammar(m);
                            msa_ids.insert(m);
                            entry_keys.insert(cat_lower.clone());
                        }
                    }
                }
            }
        }
        // Check compiled MorphemeInfo::gloss too (covers HC XML and affix glosses).
        for (m, info) in self.grammar.morphemes.iter().enumerate() {
            if info.gloss.as_deref().is_some_and(|g| fold_key(g) == needle) {
                let m = m as u32;
                self.unconditional_keys.insert_grammar(m);
                msa_ids.insert(m);
                if let Some(owner) = &info.owner {
                    entry_keys.insert(owner.entry_guid.to_ascii_lowercase());
                } else {
                    entry_keys.insert(format!("morph:{m}"));
                }
            }
        }

        // Active supplied roots matching gloss.
        let mut supplied_ids = HashSet::new();
        for sup in self.supplied_entries {
            if matches!(sup.state, ValidationState::Active)
                && !sup.gloss.trim().is_empty()
                && fold_key(&sup.gloss) == needle
            {
                self.unconditional_keys.insert_supplied(sup.id.as_str());
                supplied_ids.insert(sup.id.as_str());
            }
        }

        // 2. Morph kind ("stem", "derivational", "inflectional", "affix").
        let kind_match = match needle.as_str() {
            "stem" => Some(CatalogMsaKind::Stem),
            "derivational" => Some(CatalogMsaKind::Derivational),
            "inflectional" => Some(CatalogMsaKind::Inflectional),
            "affix" => Some(CatalogMsaKind::Affix),
            _ => None,
        };
        if let Some(target_kind) = kind_match {
            for (m, info) in self.grammar.morphemes.iter().enumerate() {
                let m = m as u32;
                if self.morpheme_matches_kind(m, target_kind) {
                    self.unconditional_keys.insert_grammar(m);
                    msa_ids.insert(m);
                    if let Some(owner) = &info.owner {
                        entry_keys.insert(owner.entry_guid.to_ascii_lowercase());
                    } else {
                        entry_keys.insert(format!("morph:{m}"));
                    }
                }
            }
            if target_kind == CatalogMsaKind::Stem {
                for sup in self.supplied_entries {
                    if matches!(sup.state, ValidationState::Active) {
                        self.unconditional_keys.insert_supplied(sup.id.as_str());
                        supplied_ids.insert(sup.id.as_str());
                    }
                }
            }
        }

        // 3. Inflection type / class (MPR feature name/abbr/xml_id or source_infl_type_guid).
        for (idx, feat) in self.grammar.mpr_features.iter().enumerate() {
            let matches_feat = fold_key(&feat.name) == needle
                || feat.xml_id.eq_ignore_ascii_case(token)
                || feat
                    .abbreviation
                    .as_deref()
                    .is_some_and(|abbr| fold_key(abbr) == needle);
            if !matches_feat {
                continue;
            }
            if let Some(ms) = self.index.mpr_entries.get(&idx) {
                for &m in ms {
                    self.unconditional_keys.insert_grammar(m);
                    msa_ids.insert(m);
                    if let Some(&entry_idx) = self.index.entry_by_morpheme.get(&m) {
                        entry_keys.insert(
                            entry_key(&self.grammar.entries[entry_idx]).to_ascii_lowercase(),
                        );
                    }
                }
            }
            if let Some(ms) = self.index.mpr_affixes.get(&idx) {
                for &m in ms {
                    self.unconditional_keys.insert_grammar(m);
                    msa_ids.insert(m);
                    entry_keys.insert(format!("morph:{m}"));
                }
            }
        }
        if let Some(ms) = self
            .index
            .morphemes_by_infl_type
            .get(&token.to_ascii_lowercase())
        {
            for &m in ms {
                self.unconditional_keys.insert_grammar(m);
                msa_ids.insert(m);
                if let Some(owner) = &self.grammar.morphemes[m as usize].owner {
                    entry_keys.insert(owner.entry_guid.to_ascii_lowercase());
                } else {
                    entry_keys.insert(format!("morph:{m}"));
                }
            }
        }

        let status = if !msa_ids.is_empty() || !supplied_ids.is_empty() {
            QueryMemberState::Followed
        } else {
            QueryMemberState::Absent
        };
        QueryMemberStatus {
            token: token.to_string(),
            kind: QueryMemberKind::Class,
            status,
            entries: entry_keys.len() as u64,
            msas: msa_ids.len() as u64,
            supplied_entries: supplied_ids.len() as u64,
        }
    }

    fn morpheme_matches_kind(&self, m: u32, target: CatalogMsaKind) -> bool {
        let info = &self.grammar.morphemes[m as usize];
        if let (Some(owner), Some(msa_guid)) =
            (info.owner.as_ref(), info.source_msa_guid.as_deref())
        {
            if let Some(cat_entry) = self.index.catalog_entry(&owner.entry_guid) {
                let target_msa = self.index.canonical_msa(msa_guid);
                if let Some(msa) = cat_entry
                    .msas
                    .iter()
                    .find(|item| self.index.canonical_msa(&item.id) == target_msa)
                {
                    return msa.kind == target;
                }
            }
        }
        if let Some(cls) = info.source_msa_class {
            return match cls {
                FwClass::MoStemMsa => target == CatalogMsaKind::Stem,
                FwClass::MoDerivAffMsa => target == CatalogMsaKind::Derivational,
                FwClass::MoInflAffMsa => target == CatalogMsaKind::Inflectional,
                FwClass::MoUnclassifiedAffixMsa => target == CatalogMsaKind::Affix,
                _ => false,
            };
        }
        match target {
            CatalogMsaKind::Stem => self.index.root_morphemes.contains(&m),
            CatalogMsaKind::Affix => self.index.affix_rule_morphemes.contains(&m),
            CatalogMsaKind::Derivational | CatalogMsaKind::Inflectional => false,
        }
    }
}

/// Builds a sound superset `screen` [`QuerySpec`] for `all_keys`, or empty if any key is unrepresentable.
#[cfg(not(target_arch = "wasm32"))]
fn build_screen_specs(
    grammar: &Grammar,
    index: &GrammarIndex<'_>,
    all_keys: &MorphemeKeySet,
) -> Vec<QuerySpec> {
    if all_keys.is_empty() {
        return Vec::new();
    }
    let mut seen: HashSet<(&str, String)> = HashSet::new();
    let mut objects: Vec<QueryObject> = Vec::new();
    let mut push = |kind: &'static str, id: String| {
        if seen.insert((kind, id.clone())) {
            objects.push(QueryObject {
                kind: kind.to_string(),
                id: Some(id),
                may_be_absent: false,
            });
        }
    };
    for key in all_keys.keys() {
        match key {
            crate::morpheme_index::MorphemeKey::Supplied(id) => {
                push(KIND_ROOT, id.as_ref().to_string());
            }
            crate::morpheme_index::MorphemeKey::Grammar(m) => {
                let m = *m;
                if let Some(&entry_idx) = index.entry_by_morpheme.get(&m) {
                    push(
                        KIND_ROOT,
                        entry_key(&grammar.entries[entry_idx]).to_string(),
                    );
                    continue;
                }
                let info = &grammar.morphemes[m as usize];
                let is_stem_class = info.source_msa_class == Some(FwClass::MoStemMsa);
                if is_stem_class {
                    if let Some(owner) = &info.owner {
                        push(KIND_ROOT, owner.entry_guid.clone());
                        continue;
                    }
                    // Clitic/stem morpheme with no entry or owner cannot be addressed via KIND_AFFIX.
                    return Vec::new();
                }
                if let Some(msa) = &info.source_msa_guid {
                    push(KIND_AFFIX, msa.clone());
                } else if let Some(infl) = &info.source_infl_type_guid {
                    push(KIND_AFFIX, infl.clone());
                } else if info.owner.is_none()
                    && !info.xml_key.is_empty()
                    && index.affix_rule_morphemes.contains(&m)
                {
                    push(KIND_AFFIX, info.xml_key.clone());
                } else {
                    return Vec::new();
                }
            }
        }
    }
    if objects.is_empty() {
        Vec::new()
    } else {
        vec![QuerySpec {
            name: "q".to_string(),
            objects,
        }]
    }
}
