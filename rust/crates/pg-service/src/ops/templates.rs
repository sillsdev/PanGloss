//! `templates`: lists inflectional templates, their ordered slots, and the affix senses in each slot for a part of speech (or all templates when `pos` is omitted). Wire shape: `docs/formats/serve-protocol.md`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pg_featstruct::{FeatureStruct, FeatureStructBuilder, FeatureValue, SymbolBits};
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder, MorphemeInfo,
    SynFeatureKind, TemplateSlotZone,
};
use pg_grammar::trace_identity::TraceRuleIdentities;
use pg_lexicon::{resolve_features, CanonicalFeature};
use pg_snapshot::FwClass;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::stems::affix_allomorph_display;
use crate::ops::ServiceOp;
use crate::response_cache::TemplatesKey;
use crate::session::Session;

const VERSION: u32 = 1;

impl ServiceOp for TemplatesRequest {
    const NAME: &'static str = "templates";
    const PANIC_MESSAGE: &'static str = "templates panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "pos",
        "includeDerivation",
        "language",
        "grammarId",
        "maxWork",
        "wordTimeoutMs",
        "maxMemMib",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot_raw(session, slot, &self, bounds)
            .map(|body| (slot, AnswerBody::Templates(TemplatesReply(body))))
    }
}

/// A `templates` request: optionally filter inflectional templates to those applicable to `pos` (including inherited templates).
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TemplatesRequest {
    /// Part of speech to query (FieldWorks GUID, abbreviation, or name, case-insensitively). Omit or send `null` for all inflectional templates.
    #[serde(default)]
    pub pos: Option<String>,
    /// Also answer `strata`, `affixRules`, and `compoundRules` (grammar-wide, not filtered by `pos`), and attach `msaClass` to each template affix. Absent or `false`: the answer is unchanged.
    #[serde(default)]
    pub include_derivation: bool,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for TemplatesRequest {
    fn validate(&self) -> Result<(), String> {
        if let Some(pos) = &self.pos {
            if pos.trim().is_empty() {
                return Err("\"pos\" must not be empty".into());
            }
        }
        Ok(())
    }
}

/// Which side of the stem a template slot attaches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SlotZone {
    Prefix,
    Suffix,
    Unspecified,
}

/// Resolved part of speech for a `templates` query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PosEntry {
    /// FieldWorks `PartOfSpeech.Guid`; omitted for HC XML grammars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    pub abbreviation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One inflectional affix sense in a template slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct AffixEntry {
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sense_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    /// FieldWorks class of `msaGuid` (`MoInflAffMsa`, `MoDerivAffMsa`, `MoUnclassifiedAffixMsa`); only with `includeDerivation`, and omitted when the source has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_class: Option<String>,
    pub forms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    pub features: Vec<CanonicalFeature>,
}

/// A part-of-speech and feature constraint, as a rule requires it or produces it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ConstraintEntry {
    /// Parts of speech the constraint names; empty when it names none.
    pub pos: Vec<PosEntry>,
    /// Head and foot features, as in `affixes[].features`.
    pub features: Vec<CanonicalFeature>,
}

/// One affix rule not emitted as an inflectional template slot affix (derivational including any placed in a template slot, unclassified, or unslotted inflectional), with what it requires and produces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct AffixRuleEntry {
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sense_guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_guid: Option<String>,
    /// FieldWorks class of `msaGuid`; omitted when the source has none (HC XML grammars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msa_class: Option<String>,
    pub forms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    /// Position kind from the first allomorph that states one: `prefix`, `suffix`, `infix`, `circumfix`, or `affix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Index into `strata` of the stratum that owns the rule.
    pub stratum: u32,
    pub requires: ConstraintEntry,
    pub produces: ConstraintEntry,
}

/// One compounding rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CompoundRuleEntry {
    /// The id `rulesFired` reports for the rule.
    pub rule_id: String,
    /// FieldWorks `MoCompoundRule` GUID; omitted for HC XML grammars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Index into `strata`, omitted when no stratum lists the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stratum: Option<u32>,
    pub max_apps: u16,
    pub head: ConstraintEntry,
    pub non_head: ConstraintEntry,
    pub output: ConstraintEntry,
    pub inflect_before_compounding: bool,
    pub derive_before_compounding: bool,
    pub require_affixed_non_head: bool,
}

/// How a stratum orders its morphological rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuleOrder {
    Linear,
    Unordered,
}

/// One stratum, in grammar order (innermost first).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StratumEntry {
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub rule_order: RuleOrder,
    /// Ids of the stratum's morphological rules in their listed order (affix and compounding rules, template rules included).
    pub rules: Vec<String>,
}

/// One slot in an inflectional template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SlotEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    pub name: String,
    pub optional: bool,
    pub zone: SlotZone,
    pub affixes: Vec<AffixEntry>,
}

/// One inflectional affix template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TemplateEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    pub name: String,
    #[serde(rename = "final")]
    pub is_final: bool,
    pub slots: Vec<SlotEntry>,
}

/// Pre-serialized `templates` answer sharing cached JSON bytes without cloning or re-serializing.
#[derive(Debug, Clone)]
pub struct TemplatesReply(pub Arc<RawValue>);

impl TemplatesReply {
    /// Raw serialized JSON object matching [`TemplatesAnswer`].
    pub fn as_raw(&self) -> &RawValue {
        &self.0
    }
}

impl Serialize for TemplatesReply {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for TemplatesReply {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        TemplatesAnswer::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        TemplatesAnswer::json_schema(generator)
    }
}

/// The answer to `templates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TemplatesAnswer {
    /// The matched part of speech when `pos` was supplied; omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<PosEntry>,
    pub templates: Vec<TemplateEntry>,
    /// With `includeDerivation`: the strata in grammar order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strata: Option<Vec<StratumEntry>>,
    /// With `includeDerivation`: affix rules outside inflectional template slots, plus any `MoDerivAffMsa` rule placed inside a template slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affix_rules: Option<Vec<AffixRuleEntry>>,
    /// With `includeDerivation`: every compounding rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compound_rules: Option<Vec<CompoundRuleEntry>>,
}

/// The `interfaces.serveOps.templates` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": TemplatesRequest::REQUEST_FIELDS,
        "errors": TemplatesRequest::ERROR_CODES,
        "reasons": ["pos_unknown"],
        "answer": ["pos", "templates"],
        "derivationAnswer": ["strata", "affixRules", "compoundRules"],
        "posFields": ["guid", "abbreviation", "name"],
        "templateFields": ["guid", "name", "final", "slots"],
        "slotFields": ["guid", "name", "optional", "zone", "affixes"],
        "slotZones": ["prefix", "suffix", "unspecified"],
        "affixFields": ["ruleId", "entryGuid", "senseGuid", "msaGuid", "forms", "gloss", "features"],
        "derivationAffixFields": ["msaClass"],
        "affixRuleFields": ["ruleId", "entryGuid", "senseGuid", "msaGuid", "msaClass", "forms", "gloss", "kind", "stratum", "requires", "produces"],
        "constraintFields": ["pos", "features"],
        "compoundRuleFields": ["ruleId", "guid", "name", "stratum", "maxApps", "head", "nonHead", "output", "inflectBeforeCompounding", "deriveBeforeCompounding", "requireAffixedNonHead"],
        "stratumFields": ["index", "name", "ruleOrder", "rules"],
        "ruleOrders": ["linear", "unordered"],
    })
}

struct ResolvedPos {
    bit: u32,
    entry: PosEntry,
}

fn find_pos(grammar: &Grammar, query: &str) -> Result<ResolvedPos, ErrorBody> {
    let q = query.trim();
    let info = grammar.syn_features.pos_info();
    if !info.is_empty() {
        let matched = info
            .iter()
            .find(|p| {
                p.guid.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(q))
                    || p.id.eq_ignore_ascii_case(q)
            })
            .or_else(|| {
                info.iter()
                    .find(|p| !p.abbreviation.is_empty() && p.abbreviation.eq_ignore_ascii_case(q))
            })
            .or_else(|| {
                info.iter().find(|p| {
                    p.name
                        .as_deref()
                        .is_some_and(|n| !n.is_empty() && n.eq_ignore_ascii_case(q))
                })
            });
        if let Some(p) = matched {
            return Ok(ResolvedPos {
                bit: p.bit,
                entry: PosEntry {
                    guid: p.guid.clone(),
                    abbreviation: p.abbreviation.clone(),
                    name: p.name.clone(),
                },
            });
        }
    } else if let SynFeatureKind::Symbolic { symbols, .. } =
        &grammar.syn_features.features[grammar.syn_features.pos.0 as usize].kind
    {
        let matched = symbols
            .iter()
            .enumerate()
            .find(|(_, (id, _))| id.eq_ignore_ascii_case(q))
            .or_else(|| {
                symbols
                    .iter()
                    .enumerate()
                    .find(|(_, (_, label))| !label.is_empty() && label.eq_ignore_ascii_case(q))
            });
        if let Some((bit, (id, label))) = matched {
            let abbreviation = if label.is_empty() {
                id.clone()
            } else {
                label.clone()
            };
            return Ok(ResolvedPos {
                bit: bit as u32,
                entry: PosEntry {
                    guid: None,
                    abbreviation,
                    name: (!label.is_empty()).then(|| label.clone()),
                },
            });
        }
    }

    Err(ErrorBody::new(
        ErrorCode::BadRequest,
        format!("unknown part of speech: {q}"),
    )
    .with_field("reason", "pos_unknown"))
}

pub(crate) fn clean_text(text: Option<&str>) -> Option<String> {
    let trimmed = text?.trim();
    (!trimmed.is_empty()).then(|| trimmed.nfc().collect())
}

pub(crate) fn collect_forms(grammar: &Grammar, allomorphs: &[AffixAllomorphDef]) -> Vec<String> {
    let mut forms = Vec::new();
    let mut seen = HashSet::new();
    for allo in allomorphs {
        if let Some(form) = affix_allomorph_display(grammar, allo).0 {
            let trimmed = form.trim();
            if !trimmed.is_empty() {
                let normalized: String = trimmed.nfc().collect();
                if seen.insert(normalized.clone()) {
                    forms.push(normalized);
                }
            }
        }
    }
    forms
}

pub(crate) fn extract_inflection_features(
    grammar: &Grammar,
    fs: &FeatureStruct,
    out: &mut Vec<CanonicalFeature>,
) -> Result<(), ErrorBody> {
    for feat_id in [grammar.syn_features.head, grammar.syn_features.foot]
        .into_iter()
        .flatten()
    {
        if let Some(FeatureValue::Complex(nested)) = fs.get(feat_id) {
            let resolved = resolve_features(grammar, nested)
                .map_err(|e| ErrorBody::new(ErrorCode::Internal, e))?;
            for feat in resolved {
                if !out.contains(&feat) {
                    out.push(feat);
                }
            }
        }
    }
    Ok(())
}

fn slot_affixes(
    grammar: &Grammar,
    rules: &[MRuleId],
    identities: &TraceRuleIdentities,
    with_class: bool,
) -> Result<Vec<AffixEntry>, ErrorBody> {
    let mut affixes = Vec::new();
    for &mrule_id in rules {
        let def = &grammar.mrules[mrule_id.0 as usize];
        let (morpheme_id, allomorphs, fs_pair) = match def {
            MorphRuleDef::AffixProcess(d) => (
                d.morpheme,
                d.allomorphs.as_slice(),
                (Some(d.required_syn_fs), Some(d.out_syn_fs)),
            ),
            MorphRuleDef::Realizational(d) => (
                d.morpheme,
                d.allomorphs.as_slice(),
                (Some(d.real_fs), Some(d.required_syn_fs)),
            ),
            // Compounds are out of scope for inflectional Build a Word (#1309).
            MorphRuleDef::Compounding(_) => continue,
        };
        let Some(info) = grammar.morphemes.get(morpheme_id.0 as usize) else {
            continue;
        };
        if info.source_msa_class == Some(FwClass::MoDerivAffMsa) {
            continue;
        }
        // Synthetic null-affix rules stand in for irregular stems at runtime; they have no authored entry or form.
        if info.source_infl_type_guid.is_some() && info.source_msa_guid.is_none() {
            continue;
        }
        let forms = collect_forms(grammar, allomorphs);
        let mut features = Vec::new();
        for fs_id in [fs_pair.0, fs_pair.1].into_iter().flatten() {
            extract_inflection_features(grammar, grammar.fs_interner.get(fs_id), &mut features)?;
        }
        let rule_id = identities.morph_rule(mrule_id).key.clone();
        let first = affixes.len();
        push_affix_senses(grammar, rule_id, info, forms, features, &mut affixes);
        if with_class {
            for affix in &mut affixes[first..] {
                affix.msa_class = info.source_msa_class.and_then(class_name);
            }
        }
    }
    Ok(affixes)
}

fn push_affix_senses(
    grammar: &Grammar,
    rule_id: String,
    info: &MorphemeInfo,
    forms: Vec<String>,
    features: Vec<CanonicalFeature>,
    out: &mut Vec<AffixEntry>,
) {
    let entry_guid = info.owner.as_ref().map(|o| o.entry_guid.clone());
    let msa_guid = info.source_msa_guid.clone();
    if let (Some(entry), Some(msa)) = (&entry_guid, &msa_guid) {
        let senses: Vec<&String> = grammar
            .sense_msas
            .iter()
            .filter_map(|(sense_guid, (s_entry, s_msa))| {
                (s_entry == entry && grammar.representative_msa(s_msa) == msa).then_some(sense_guid)
            })
            .collect();
        if !senses.is_empty() {
            for sense_guid in senses {
                out.push(AffixEntry {
                    rule_id: rule_id.clone(),
                    entry_guid: Some(entry.clone()),
                    sense_guid: Some(sense_guid.clone()),
                    msa_guid: Some(msa.clone()),
                    msa_class: None,
                    forms: forms.clone(),
                    gloss: clean_text(grammar.sense_gloss(sense_guid)),
                    features: features.clone(),
                });
            }
            return;
        }
    }
    out.push(AffixEntry {
        rule_id,
        entry_guid,
        sense_guid: None,
        msa_guid,
        msa_class: None,
        forms,
        gloss: clean_text(info.gloss.as_deref()),
        features,
    });
}

pub(crate) fn slot_zone(zone: TemplateSlotZone) -> SlotZone {
    match zone {
        TemplateSlotZone::Prefix => SlotZone::Prefix,
        TemplateSlotZone::Suffix => SlotZone::Suffix,
        TemplateSlotZone::LegacyUnspecified => SlotZone::Unspecified,
    }
}

/// Answers one `templates` request as a cached pre-serialized JSON object.
pub(crate) fn run_slot_raw(
    session: &Session,
    slot_idx: usize,
    request: &TemplatesRequest,
    bounds: &Bounds,
) -> Result<Arc<RawValue>, ErrorBody> {
    let key = TemplatesKey {
        slot_idx,
        slot_revision: session.overlay.lexicon_revision_of(slot_idx),
        pos: request.pos.clone(),
        include_derivation: request.include_derivation,
    };
    if let Some(hit) = session
        .overlay
        .templates
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
    {
        return Ok(hit);
    }
    let answer = compute_slot(session, slot_idx, request, bounds)?;
    let json = serde_json::to_string(&answer)
        .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?;
    let raw: Arc<RawValue> = Arc::from(
        RawValue::from_string(json)
            .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?,
    );
    session
        .overlay
        .templates
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, Arc::clone(&raw));
    Ok(raw)
}

fn compute_slot(
    session: &Session,
    slot_idx: usize,
    request: &TemplatesRequest,
    _bounds: &Bounds,
) -> Result<TemplatesAnswer, ErrorBody> {
    let grammar = session.grammar_of(slot_idx);
    let resolved = request
        .pos
        .as_deref()
        .map(|q| find_pos(grammar, q))
        .transpose()?;
    let pos_fs = resolved.as_ref().map(|r| {
        let mut b = FeatureStructBuilder::new();
        let mut bits = SymbolBits::EMPTY;
        bits.set(r.bit);
        b.add(grammar.syn_features.pos, FeatureValue::Symbolic(bits));
        b.build()
    });

    let identities = &session.rule_identities_of(slot_idx).identities;
    let mut templates = Vec::new();
    for tmpl in &grammar.templates {
        if let Some(ref fs) = pos_fs {
            let req = grammar.fs_interner.get(tmpl.required_syn_fs);
            if !pg_featstruct::is_unifiable(fs, req) {
                continue;
            }
        }
        let mut slots = Vec::with_capacity(tmpl.slots.len());
        for slot in &tmpl.slots {
            let affixes =
                slot_affixes(grammar, &slot.rules, identities, request.include_derivation)?;
            slots.push(SlotEntry {
                guid: slot.source_guid.clone(),
                name: slot.name.clone().unwrap_or_default(),
                optional: slot.optional,
                zone: slot_zone(slot.zone),
                affixes,
            });
        }
        templates.push(TemplateEntry {
            guid: tmpl.source_guid.clone(),
            name: tmpl.name.clone().unwrap_or_default(),
            is_final: tmpl.is_final,
            slots,
        });
    }

    let (strata, affix_rules, compound_rules) = if request.include_derivation {
        let layers = derivation_layers(grammar, identities)?;
        (Some(layers.0), Some(layers.1), Some(layers.2))
    } else {
        (None, None, None)
    };
    Ok(TemplatesAnswer {
        pos: resolved.map(|r| r.entry),
        templates,
        strata,
        affix_rules,
        compound_rules,
    })
}

/// The parts of speech named by `fs`, then its head and foot features.
pub(crate) fn constraint(
    grammar: &Grammar,
    fs: &FeatureStruct,
) -> Result<ConstraintEntry, ErrorBody> {
    let mut pos = Vec::new();
    if let Some(FeatureValue::Symbolic(bits)) = fs.get(grammar.syn_features.pos) {
        let info = grammar.syn_features.pos_info();
        if !info.is_empty() {
            pos.extend(info.iter().filter(|p| bits.get(p.bit)).map(|p| PosEntry {
                guid: p.guid.clone(),
                abbreviation: p.abbreviation.clone(),
                name: p.name.clone(),
            }));
        } else if let SynFeatureKind::Symbolic { symbols, .. } =
            &grammar.syn_features.features[grammar.syn_features.pos.0 as usize].kind
        {
            for (bit, (id, label)) in symbols.iter().enumerate() {
                if bits.get(bit as u32) {
                    pos.push(PosEntry {
                        guid: None,
                        abbreviation: if label.is_empty() {
                            id.clone()
                        } else {
                            label.clone()
                        },
                        name: (!label.is_empty()).then(|| label.clone()),
                    });
                }
            }
        }
    }
    let mut features = Vec::new();
    extract_inflection_features(grammar, fs, &mut features)?;
    Ok(ConstraintEntry { pos, features })
}

/// The first specific position kind an allomorph states, falling back to the first kind reported.
pub(crate) fn affix_kind(grammar: &Grammar, allomorphs: &[AffixAllomorphDef]) -> Option<String> {
    let mut fallback = None;
    for allo in allomorphs {
        if let Some(kind) = affix_allomorph_display(grammar, allo).1 {
            if kind != "affix" {
                return Some(kind.to_owned());
            }
            if fallback.is_none() {
                fallback = Some(kind);
            }
        }
    }
    fallback.map(str::to_owned)
}

type DerivationLayers = (
    Vec<StratumEntry>,
    Vec<AffixRuleEntry>,
    Vec<CompoundRuleEntry>,
);

/// Strata, non-template affix rules (plus any `MoDerivAffMsa` rule placed inside a template slot), and all compounding rules, each in grammar order.
fn derivation_layers(
    grammar: &Grammar,
    identities: &TraceRuleIdentities,
) -> Result<DerivationLayers, ErrorBody> {
    let mut strata = Vec::with_capacity(grammar.strata.len());
    let mut stratum_of_rule: HashMap<u32, u32> = HashMap::new();
    for (index, stratum) in grammar.strata.iter().enumerate() {
        let mut seen_rules: HashSet<u32> = HashSet::new();
        let mut rules = Vec::with_capacity(stratum.mrules.len());
        for &rule in &stratum.mrules {
            stratum_of_rule.entry(rule.0).or_insert(index as u32);
            if seen_rules.insert(rule.0) {
                rules.push(identities.morph_rule(rule).key.clone());
            }
        }
        for &template_id in &stratum.templates {
            if let Some(template) = grammar.templates.get(template_id.0 as usize) {
                for slot in &template.slots {
                    for &rule in &slot.rules {
                        stratum_of_rule.entry(rule.0).or_insert(index as u32);
                        if seen_rules.insert(rule.0) {
                            rules.push(identities.morph_rule(rule).key.clone());
                        }
                    }
                }
            }
        }
        strata.push(StratumEntry {
            index: index as u32,
            name: clean_text(stratum.name.as_deref()),
            rule_order: match stratum.mrule_order {
                MorphRuleOrder::Linear => RuleOrder::Linear,
                MorphRuleOrder::Unordered => RuleOrder::Unordered,
            },
            rules,
        });
    }

    let in_slot: HashSet<u32> = grammar
        .templates
        .iter()
        .flat_map(|t| &t.slots)
        .flat_map(|s| &s.rules)
        .map(|r| r.0)
        .collect();

    let mut affix_rules = Vec::new();
    let mut compound_rules = Vec::new();
    for (idx, def) in grammar.mrules.iter().enumerate() {
        let mrule_id = MRuleId(idx as _);
        let rule_id = identities.morph_rule(mrule_id).key.clone();
        let (morpheme, allomorphs, requires_fs, produces_fs, in_template) = match def {
            MorphRuleDef::AffixProcess(d) => (
                d.morpheme,
                d.allomorphs.as_slice(),
                d.required_syn_fs,
                d.out_syn_fs,
                d.is_template_rule || in_slot.contains(&(idx as u32)),
            ),
            MorphRuleDef::Realizational(d) => (
                d.morpheme,
                d.allomorphs.as_slice(),
                d.required_syn_fs,
                d.real_fs,
                in_slot.contains(&(idx as u32)),
            ),
            MorphRuleDef::Compounding(d) => {
                compound_rules.push(CompoundRuleEntry {
                    rule_id,
                    guid: d.source_guid.clone(),
                    name: clean_text(d.name.as_deref()),
                    stratum: stratum_of_rule.get(&(idx as u32)).copied(),
                    max_apps: d.max_apps,
                    head: constraint(grammar, grammar.fs_interner.get(d.head_required_syn_fs))?,
                    non_head: constraint(
                        grammar,
                        grammar.fs_interner.get(d.non_head_required_syn_fs),
                    )?,
                    output: constraint(grammar, grammar.fs_interner.get(d.out_syn_fs))?,
                    inflect_before_compounding: d.inflect_before_compounding,
                    derive_before_compounding: d.derive_before_compounding,
                    require_affixed_non_head: d.require_affixed_non_head,
                });
                continue;
            }
        };
        let Some(info) = grammar.morphemes.get(morpheme.0 as usize) else {
            continue;
        };
        // Keep MoDerivAffMsa rules even inside template slots because slot_affixes omits them.
        if in_template && info.source_msa_class != Some(FwClass::MoDerivAffMsa) {
            continue;
        }
        // Synthetic null-affix rules for irregular stems have no authored entry or form.
        if info.source_infl_type_guid.is_some() && info.source_msa_guid.is_none() {
            continue;
        }
        let requires = constraint(grammar, grammar.fs_interner.get(requires_fs))?;
        let produces = constraint(grammar, grammar.fs_interner.get(produces_fs))?;
        let kind = affix_kind(grammar, allomorphs);
        let Some(stratum) = stratum_of_rule.get(&(idx as u32)).copied().or_else(|| {
            ((info.stratum.0 as usize) < grammar.strata.len()).then_some(u32::from(info.stratum.0))
        }) else {
            // An orphaned rule whose stored stratum is out of range cannot index `strata`.
            continue;
        };
        let mut senses = Vec::new();
        push_affix_senses(
            grammar,
            rule_id,
            info,
            collect_forms(grammar, allomorphs),
            Vec::new(),
            &mut senses,
        );
        for sense in senses {
            affix_rules.push(AffixRuleEntry {
                rule_id: sense.rule_id,
                entry_guid: sense.entry_guid,
                sense_guid: sense.sense_guid,
                msa_guid: sense.msa_guid,
                msa_class: info.source_msa_class.and_then(class_name),
                forms: sense.forms,
                gloss: sense.gloss,
                kind: kind.clone(),
                stratum,
                requires: requires.clone(),
                produces: produces.clone(),
            });
        }
    }
    Ok((strata, affix_rules, compound_rules))
}

/// The LCM class name of a known MSA, omitting unknown or non-MSA variants.
pub(crate) fn class_name(class: FwClass) -> Option<String> {
    let name = crate::ops::generate::request::format_msa_class(class);
    (name != "unsupported").then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_grammar::model::{AllomorphSource, SourceMorphPlacement};

    #[test]
    fn class_name_matches_generate_and_omits_non_msa_variants() {
        assert_eq!(class_name(FwClass::MoStemMsa).as_deref(), Some("MoStemMsa"));
        assert_eq!(
            class_name(FwClass::MoInflAffMsa).as_deref(),
            Some("MoInflAffMsa")
        );
        assert_eq!(
            class_name(FwClass::MoDerivAffMsa).as_deref(),
            Some("MoDerivAffMsa")
        );
        assert_eq!(
            class_name(FwClass::MoUnclassifiedAffixMsa).as_deref(),
            Some("MoUnclassifiedAffixMsa")
        );
        assert_eq!(class_name(FwClass::LexEntry), None);
    }

    #[test]
    fn affix_kind_prefers_specific_kind_over_generic_affix_fallback() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language id="lang">
    <Name>Test</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1"><Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions><BoundaryDefinition id="b1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum id="s1" characterDefinitionTable="t1" morphologicalRules="mrTwo">
        <Name>Morph</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrTwo" requiredPartsOfSpeech="posN">
            <Name>Two</Name>
            <MorphemeId>TWO</MorphemeId>
            <Gloss>TWO</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="srCopy">
                <MorphologicalInput>
                  <PhoneticSequence id="seq0">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="seq0" /></MorphologicalOutput>
              </MorphologicalSubrule>
              <MorphologicalSubrule id="srSuffix">
                <MorphologicalInput>
                  <PhoneticSequence id="seq1">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seq1" />
                  <InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let mut grammar = pg_grammar::load::load(xml).expect("xml loads");
        grammar.allomorph_sources = vec![
            AllomorphSource {
                form_guids: vec![None],
                form_texts: vec![Some("a".into())],
                omitted: false,
                placement: SourceMorphPlacement::Append,
            },
            AllomorphSource {
                form_guids: vec![None],
                form_texts: vec![Some("-s".into())],
                omitted: false,
                placement: SourceMorphPlacement::Append,
            },
        ];
        let allomorphs = match &grammar.mrules[0] {
            MorphRuleDef::AffixProcess(d) => d.allomorphs.as_slice(),
            _ => panic!("expected affix process"),
        };
        assert_eq!(allomorphs.len(), 2);
        // Guard that allomorph 0 really yields the generic "affix" fallback.
        assert_eq!(
            affix_allomorph_display(&grammar, &allomorphs[0]).1,
            Some("affix")
        );
        assert_eq!(affix_kind(&grammar, allomorphs).as_deref(), Some("suffix"));
    }

    #[test]
    fn derivation_layers_includes_hc_slot_only_rules_and_skips_out_of_range_stratum() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language id="lang">
    <Name>Test</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1"><Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions><BoundaryDefinition id="b1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum id="s1" characterDefinitionTable="t1">
        <Name>Morph</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrSlotOnly" requiredPartsOfSpeech="posN">
            <Name>SlotOnly</Name>
            <MorphemeId>SO</MorphemeId>
            <Gloss>SO</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sr1">
                <MorphologicalInput>
                  <PhoneticSequence id="seqStem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seqStem" />
                  <InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrOrphan" requiredPartsOfSpeech="posN">
            <Name>Orphan</Name>
            <MorphemeId>OR</MorphemeId>
            <Gloss>OR</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sr2">
                <MorphologicalInput>
                  <PhoneticSequence id="seqStem2">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="seqStem2" />
                  <InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate id="atN" requiredPartsOfSpeech="posN" final="true">
            <Name>NounTmpl</Name>
            <Slot optional="true" morphologicalRules="mrSlotOnly"><Name>NumSlot</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let mut grammar = pg_grammar::load::load(xml).expect("xml loads");
        let orphan_morpheme = match &grammar.mrules[1] {
            MorphRuleDef::AffixProcess(d) => d.morpheme.0 as usize,
            _ => panic!("expected affix process"),
        };
        grammar.morphemes[orphan_morpheme].stratum = pg_grammar::model::StratumId(9);
        let identities = TraceRuleIdentities::build(&grammar);
        let (strata, affix_rules, _) = derivation_layers(&grammar, &identities).expect("layers");
        assert_eq!(strata[0].rules, vec!["mrSlotOnly"]);
        assert!(
            affix_rules.iter().all(|r| r.rule_id != "mrOrphan"),
            "out-of-range orphaned rule must be skipped: {affix_rules:?}"
        );
    }
}
