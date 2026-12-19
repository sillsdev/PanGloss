//! `effects`: which phonological rules can change one morpheme, never claiming "cannot change" without proof; bleeding is out of scope and feeding is answered conservatively (`may_be_fed`).
//! Wire shape and limits: `docs/formats/serve-protocol.md`.

use std::collections::HashMap;
use web_time::Instant;

use serde::Serialize;

use pg_fst::work::WorkBudget;

use pg_grammar::model::{
    AffixAllomorphDef, AllomorphId, Grammar, LexEntryId, MRuleId, OutputAction, PRuleId, Pattern,
    PhonRuleDef, TableId,
};
use pg_parse::source_identity::{
    resolve_authored_morpheme, ResolvedMorphemeOwner, SourceIdentityError,
};
use pg_rules::pattern_match::{
    compile_match_as_engine, compile_straddle, has_edge_marker, has_underspecified_segment,
    segment_byte_spans, segment_count, CompiledMatch, StraddleProbes,
};
use pg_rules::rule_text::{rule_text, RuleText, NON_LOCAL_CRITERIA, OUTPUT_ALTERED_REASONS};
use pg_rules::shape_feat::segment_with_features;
use pg_snapshot::FwClass;
use serde_json::{json, Value};

use crate::bounds::{Bounds, DEFAULT_MAX_WORK, DEFAULT_WORD_TIMEOUT_MS, MAX_WORD_TIMEOUT_MS};
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode};
use crate::ops::{generate, ServiceOp};
use crate::session::Session;
use crate::stop::StopReason;

mod request;
use request::ROOTS_PER_ENVIRONMENT_MAX;
pub use request::{Edge, EffectsRequest, MorphemeRef};
const VERSION: u32 = 1;
const DEFAULT_ROOTS_PER_ENVIRONMENT: usize = 3;

impl ServiceOp for EffectsRequest {
    const NAME: &'static str = "effects";
    const PANIC_MESSAGE: &'static str = "effects scan panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "morpheme",
        "edges",
        "rootsPerEnvironment",
        "language",
        "grammarId",
    ];
    const ERROR_CODES: &'static [&'static str] = &[
        "bad_request",
        "form_not_segmentable",
        "unknown_morpheme",
        "ambiguous_identity",
        "authored_identity_unavailable",
        "internal",
    ];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Effects(body)))
    }
}

const STOP_REASONS: [StopReason; 3] = [
    StopReason::WorkLimit,
    StopReason::Deadline,
    StopReason::Cancelled,
];
const MAY_APPLY: [&str; 2] = ["unknown", "notOnForm"];
/// The `reason` of a `notOnForm` verdict. It is a code, and `notOnForm` is never a claim that the rule cannot change the form.
const NO_LHS_MATCH: &str = "no_lhs_match";
/// Matcher work units one allomorph-against-subrule scan may use before its answer is `unknown`.
const MATCH_WORK_PER_UNIT: usize = 5_000_000;
const EDGES: [&str; 2] = ["left", "right"];
const RESULT_FIELDS: [&str; 7] = [
    "complete",
    "stopReason",
    "partial",
    "morpheme",
    "allomorphs",
    "effects",
    "limits",
];
const EFFECT_FIELDS: [&str; 19] = [
    "rule",
    "subrule",
    "allomorphId",
    "edge",
    "mayApply",
    "reason",
    "lhsSpans",
    "lhs",
    "environment",
    "matchPattern",
    "rhs",
    "boundaryMarker",
    "unprintable",
    "nonLocal",
    "nonLocalReasons",
    "outputMatchPattern",
    "outputUnprintable",
    "outputMayBeAltered",
    "outputMayBeAlteredReasons",
];
/// The `part` of an `unprintable` entry.
const UNPRINTABLE_PARTS: [&str; 6] = [
    "lhs",
    "environment",
    "matchPattern",
    "rhs",
    "rule",
    "outputMatchPattern",
];
/// Every `reason` an effect carries.
const REASONS: [&str; 12] = [
    "environment_unchecked",
    "lhs_may_straddle_edge",
    "empty_lhs_epenthesis",
    "lhs_not_modelable",
    "lhs_boundary",
    "underspecified_segments",
    "stratum_precedes_morpheme",
    "lhs_match_budget",
    "form_not_segmentable_in_stratum",
    "form_partly_unmodelled",
    "may_be_fed",
    NO_LHS_MATCH,
];
const ALLOMORPH_FIELDS: [&str; 4] = ["allomorphId", "form", "segments", "formPartial"];
const MSA_CLASSES: [FwClass; 4] = [
    FwClass::MoStemMsa,
    FwClass::MoInflAffMsa,
    FwClass::MoDerivAffMsa,
    FwClass::MoUnclassifiedAffixMsa,
];

/// The `interfaces.serveOps.effects` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "limits": {
            "rootsPerEnvironmentMax": ROOTS_PER_ENVIRONMENT_MAX,
            "defaultRootsPerEnvironment": DEFAULT_ROOTS_PER_ENVIRONMENT,
            "defaultMaxWork": DEFAULT_MAX_WORK,
            "defaultWordTimeoutMs": DEFAULT_WORD_TIMEOUT_MS,
            "maxWordTimeoutMs": MAX_WORD_TIMEOUT_MS,
        },
        "nonLocalCriteria": NON_LOCAL_CRITERIA,
        "outputAlteredReasons": OUTPUT_ALTERED_REASONS,
        "outputMatchPattern": "where the rule's output sits immediately after this rule applies: the environment with the target replaced by what the rule writes (lhs unified with rhs as the engine does), as match text; hand it to match with boundaryMarker when set. Null with an outputUnprintable entry (part outputMatchPattern, typed reason) when it cannot be exact; never approximate. Later rules can change those segments or their environment: outputMayBeAltered is true when the rule is nonLocal a later rule in the same or a later stratum could rewrite a segment the pattern covers, the rule's own output can satisfy its own environment at another site (selfInteraction), or a later stratum has a morphological rule that is not a plain prefix or suffix (laterMorphology); all conservative, with outputMayBeAlteredReasons [{reason, rule}]; null when there is no pattern",
        "request": crate::envelope::with_bounds(EffectsRequest::REQUEST_FIELDS),
        "edges": EDGES,
        "errors": EffectsRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&STOP_REASONS),
        "mayApply": MAY_APPLY,
        "reasons": REASONS,
        "listedRuleReasons": "the loader's own text for a rule that is not compiled or disabled",
        "resultFields": RESULT_FIELDS,
        "allomorphFields": ALLOMORPH_FIELDS,
        "effectFields": EFFECT_FIELDS,
        "unprintableParts": UNPRINTABLE_PARTS,
        "unprintableReasons": pg_rules::pattern_text::UNPRINTABLE_REASONS,
        "ruleText": "lhs, environment (left _ right) and rhs are pattern text in the syntax serve match reads, printed exactly or null with an unprintable entry; matchPattern is lhs / environment, to hand match with boundaryMarker when set. A subrule is one rhs alternative; nonLocal is null for a rule that is not compiled",
        "contract": "conservative: a rule is never claimed unable to change a form without proof; unproven is unknown with a reason. notOnForm (reason no_lhs_match) means the rule's target has no match on the allomorph's own form, including across its morpheme edges, and nothing earlier can change the form: no earlier rule in application order is anything but notOnForm on it (else may_be_fed), and no affix modifies stem material. It is not 'cannot change': bleeding is not considered",
    })
}

const EDGE_ORDER: [Edge; 2] = [Edge::Left, Edge::Right];

/// Whether a rule can apply to the morpheme's form; never a claim that it cannot change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum MayApply {
    Unknown,
    NotOnForm,
}

/// A phonological rule as the grammar names it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuleRef {
    /// `rewrite` or `metathesis`; `null` for a rule the stratum lists but the grammar lacks.
    pub kind: Option<String>,
    pub id: Option<String>,
    /// The id when it is a canonical GUID.
    pub guid: Option<String>,
    pub name: Option<String>,
    /// `null` for a rule that is not in a stratum.
    pub stratum: Option<String>,
    pub ordinal: Option<usize>,
    /// `compiled`, or why the rule is listed without analysis.
    pub status: String,
}

/// A part of a rule that has no exact match text.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Unprintable {
    pub part: String,
    pub reason: String,
}

/// Why a rule's output pattern may be rewritten by a later rule.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AlteredReason {
    pub reason: String,
    pub rule: Option<String>,
}

/// One rule, one allomorph, one edge.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Effect {
    pub rule: RuleRef,
    /// Which rewrite subrule; `null` for a rule with no subrules or a metathesis rule.
    pub subrule: Option<usize>,
    pub allomorph_id: u32,
    pub edge: Edge,
    pub may_apply: MayApply,
    pub reason: String,
    /// Where the left-hand side matches inside the form, `[start, end)` in segments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lhs_spans: Option<Vec<[usize; 2]>>,
    pub lhs: Option<String>,
    pub environment: Option<String>,
    pub match_pattern: Option<String>,
    pub rhs: Option<String>,
    pub boundary_marker: Option<String>,
    pub unprintable: Vec<Unprintable>,
    pub non_local: Option<bool>,
    pub non_local_reasons: Vec<String>,
    pub output_match_pattern: Option<String>,
    pub output_unprintable: Vec<Unprintable>,
    pub output_may_be_altered: Option<bool>,
    pub output_may_be_altered_reasons: Vec<AlteredReason>,
}

/// The morpheme as resolved.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MorphemeEcho {
    pub entry_guid: String,
    pub msa_guid: String,
    /// The LibLCM class name of the analysis.
    pub msa_class: String,
}

/// One allomorph of the morpheme.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct AllomorphEntry {
    pub allomorph_id: u32,
    pub form: String,
    pub segments: Vec<String>,
    /// The form holds only the segments the allomorph itself writes.
    pub form_partial: bool,
}

/// The limits the scan ran under.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct EffectsLimits {
    pub max_work: usize,
    pub word_timeout_ms: u64,
    pub roots_per_environment: usize,
}

/// The answer to `effects`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct EffectsAnswer {
    pub complete: bool,
    pub stop_reason: Option<StopReason>,
    /// True when the scan stopped, so `effects` lists only the rules reached.
    pub partial: bool,
    pub morpheme: MorphemeEcho,
    pub allomorphs: Vec<AllomorphEntry>,
    pub effects: Vec<Effect>,
    pub limits: EffectsLimits,
}

struct Morpheme {
    owner: ResolvedMorphemeOwner,
    class: FwClass,
}

fn resolve(g: &Grammar, entry: &str, msa: &str) -> Result<Morpheme, ErrorBody> {
    let mut hits = Vec::new();
    let mut ambiguous = false;
    let mut unavailable = false;
    let mut unknown_entry = false;
    for class in MSA_CLASSES {
        match resolve_authored_morpheme(g, entry, msa, class) {
            Ok(found) => hits.push(Morpheme {
                owner: found.owner,
                class,
            }),
            Err(SourceIdentityError::AmbiguousIdentity) => ambiguous = true,
            Err(
                SourceIdentityError::EmptyLexicon
                | SourceIdentityError::AuthoredIdentityUnavailable,
            ) => unavailable = true,
            Err(SourceIdentityError::UnknownEntry) => unknown_entry = true,
            Err(_) => {}
        }
    }
    if unavailable {
        return Err(ErrorBody::new(
            ErrorCode::AuthoredIdentityUnavailable,
            "the project carries no authored FieldWorks identity",
        ));
    }
    if ambiguous || hits.len() > 1 {
        return Err(ErrorBody::new(
            ErrorCode::AmbiguousIdentity,
            format!("entry {entry} and MSA {msa} address more than one compiled morpheme"),
        ));
    }
    match hits.pop() {
        Some(m) => Ok(m),
        None if unknown_entry => Err(ErrorBody::new(
            ErrorCode::UnknownMorpheme,
            format!("no entry {entry}"),
        )),
        None => Err(ErrorBody::new(
            ErrorCode::UnknownMorpheme,
            format!("no morpheme with entry {entry} and MSA {msa}"),
        )),
    }
}

/// One allomorph of the morpheme under analysis.
struct AllomorphForm {
    id: AllomorphId,
    text: String,
    segments: Vec<String>,
    /// The stretches of text the allomorph itself writes, each flanked by unknown material: a root is one run, an affix one per run of inserted segments between copied or modified stem material.
    runs: Vec<String>,
    /// The form holds only the segments the allomorph itself writes; copied or modified material of the stem is not in it.
    partial: bool,
    /// The allomorph also writes material this form does not hold (a modified part or an inserted context), so no rule can be ruled out on it.
    opaque: bool,
}

/// The form's segments, or the reason it cannot be segmented; never an empty list standing for failure.
fn segments_of(g: &Grammar, table: TableId, text: &str) -> Result<Vec<String>, String> {
    let table_ref = &g.char_tables[table.0 as usize];
    let shape = segment_with_features(g, table_ref, text)
        .map_err(|e| format!("form {text:?} does not segment against its stratum table: {e}"))?;
    let nfd = pg_grammar::nfd::nfd(text);
    segment_byte_spans(table_ref, &shape, &nfd)
        .map(|spans| spans.iter().map(|(s, e)| nfd[*s..*e].to_string()).collect())
        .ok_or_else(|| format!("form {text:?} has no segment spans"))
}

fn root_forms(g: &Grammar, entry: LexEntryId) -> Result<Vec<AllomorphForm>, String> {
    let def = &g.entries[entry.0 as usize];
    let stratum = g.morphemes[def.morpheme.0 as usize].stratum;
    let table = g.strata[stratum.0 as usize].table;
    def.allomorphs
        .iter()
        .map(|a| {
            Ok(AllomorphForm {
                id: a.id,
                text: a.shape.text.clone(),
                segments: segments_of(g, table, &a.shape.text)?,
                runs: vec![a.shape.text.clone()],
                partial: false,
                opaque: false,
            })
        })
        .collect()
}

fn affix_forms(g: &Grammar, rule: MRuleId) -> Result<Vec<AllomorphForm>, String> {
    let Some(allomorphs) = g.mrules[rule.0 as usize].affix_allomorphs() else {
        return Ok(Vec::new());
    };
    allomorphs.iter().map(|a| affix_form(g, a)).collect()
}

/// Each inserted fragment is segmented against its own table, so a process mixing tables is read correctly.
fn affix_form(g: &Grammar, a: &AffixAllomorphDef) -> Result<AllomorphForm, String> {
    let mut text = String::new();
    let mut segments = Vec::new();
    let mut runs: Vec<String> = Vec::new();
    let mut partial = false;
    let mut opaque = false;
    let mut open = false;
    let mut copied = Vec::new();
    for action in &a.rhs {
        match action {
            OutputAction::InsertSegments { table, shape } => {
                text.push_str(&shape.text);
                segments.extend(segments_of(g, *table, &shape.text)?);
                if open {
                    runs.last_mut()
                        .expect("an open run exists")
                        .push_str(&shape.text);
                } else {
                    runs.push(shape.text.clone());
                    open = true;
                }
            }
            OutputAction::Copy(part) | OutputAction::Modify(part, _) => {
                partial = true;
                open = false;
                // A part written twice is a reduplicant: stem material the form does not hold.
                opaque |= !matches!(action, OutputAction::Copy(_)) || copied.contains(part);
                copied.push(*part);
            }
            OutputAction::InsertContext(_) => {
                partial = true;
                open = false;
                opaque = true;
            }
        }
    }
    // An allomorph that writes no segment of its own but copies stem material is a reduplication or a null affix; the stem it copies is not this form.
    opaque |= runs.is_empty() && partial;
    Ok(AllomorphForm {
        id: a.id,
        segments,
        text,
        runs,
        partial,
        opaque,
    })
}

/// One subrule (or a metathesis rule's whole pattern) of one phonological rule, in application order.
struct RuleItem {
    rule: RuleRef,
    subrule: Option<usize>,
    /// A rule that is not in the compiled grammar is listed with this reason and no analysis.
    unlisted: Option<String>,
    /// Index into `Grammar::prules` and the stratum the rule runs in; meaningless when `unlisted`.
    prule: usize,
    stratum: usize,
    /// The rule row as match text; `None` for a rule that is not in the compiled grammar.
    text: Option<RuleText>,
}

fn rule_items(g: &Grammar) -> Vec<RuleItem> {
    let mut items = Vec::new();
    for (stratum_index, stratum) in g.strata.iter().enumerate() {
        let stratum_name = stratum
            .name
            .clone()
            .unwrap_or_else(|| format!("stratum#{stratum_index}"));
        for (ordinal, PRuleId(index)) in stratum.prules.iter().enumerate() {
            let Some(rule) = g.prules.get(*index as usize) else {
                items.push(RuleItem {
                    rule: RuleRef {
                        kind: None,
                        id: None,
                        guid: None,
                        name: None,
                        stratum: Some(stratum_name.clone()),
                        ordinal: Some(ordinal),
                        status: "not_compiled".into(),
                    },
                    subrule: None,
                    unlisted: Some(format!("stratum lists missing rule index {index}")),
                    prule: 0,
                    stratum: 0,
                    text: None,
                });
                continue;
            };
            let (kind, xml_id, name, subrules) = match rule {
                PhonRuleDef::Rewrite(r) => ("rewrite", &r.xml_id, &r.name, r.subrules.len().max(1)),
                PhonRuleDef::Metathesis(r) => ("metathesis", &r.xml_id, &r.name, 1),
            };
            let guid = Some(xml_id.clone()).filter(|text| looks_like_guid(text));
            for sub_index in 0..subrules {
                let subrule = match rule {
                    PhonRuleDef::Rewrite(r) if !r.subrules.is_empty() => Some(sub_index),
                    _ => None,
                };
                items.push(RuleItem {
                    rule: RuleRef {
                        kind: Some(kind.to_string()),
                        id: Some(xml_id.clone()),
                        guid: guid.clone(),
                        name: name.clone(),
                        stratum: Some(stratum_name.clone()),
                        ordinal: Some(ordinal),
                        status: "compiled".into(),
                    },
                    subrule,
                    unlisted: None,
                    prule: *index as usize,
                    stratum: stratum_index,
                    text: Some({
                        let mut text = rule_text(g, rule, sub_index, stratum.table);
                        text.with_alteration(g, stratum_index, ordinal);
                        text
                    }),
                });
            }
        }
    }
    for skipped in &g.skipped_prules {
        items.push(RuleItem {
            rule: RuleRef {
                kind: Some(skipped.kind.to_string()),
                id: Some(skipped.guid.clone()),
                guid: Some(skipped.guid.clone()).filter(|text| looks_like_guid(text)),
                name: skipped.name.clone(),
                stratum: None,
                ordinal: None,
                status: skipped.status.to_string(),
            },
            subrule: None,
            unlisted: Some(skipped.reason.clone()),
            prule: 0,
            stratum: 0,
            text: None,
        });
    }
    items
}

/// The rule's match text and its `nonLocal` verdict, set on one effect row; a rule that is not compiled has no text and an unknown `nonLocal`.
fn add_rule_text(effect: &mut Effect, text: Option<&RuleText>) {
    let not_printed = || {
        vec![Unprintable {
            part: "rule".into(),
            reason: "rule_not_printed".into(),
        }]
    };
    let unprintable = |parts: &[(&'static str, &'static str)]| {
        parts
            .iter()
            .map(|(part, reason)| Unprintable {
                part: (*part).into(),
                reason: (*reason).into(),
            })
            .collect()
    };
    let Some(text) = text else {
        effect.unprintable = not_printed();
        effect.output_unprintable = not_printed();
        return;
    };
    effect.lhs = text.lhs.clone();
    effect.environment = text.environment.clone();
    effect.match_pattern = text.match_pattern.clone();
    effect.rhs = text.rhs.clone();
    effect.boundary_marker = text.boundary_marker.clone();
    effect.unprintable = unprintable(&text.unprintable);
    effect.non_local = Some(!text.non_local.is_empty());
    effect.non_local_reasons = text.non_local.iter().map(|r| (*r).to_string()).collect();
    effect.output_match_pattern = text.output_match_pattern.clone();
    effect.output_unprintable = unprintable(&text.output_unprintable);
    effect.output_may_be_altered = text.output_may_be_altered;
    effect.output_may_be_altered_reasons = text
        .output_altered_reasons
        .iter()
        .map(|(reason, rule)| AlteredReason {
            reason: (*reason).into(),
            rule: rule.clone(),
        })
        .collect();
}

/// What the form of one allomorph says about one phonological rule's left-hand side.
#[derive(Clone)]
enum LhsVerdict {
    /// The whole left-hand side matches inside the form at these `[start, end)` segment spans.
    Inside(Vec<(usize, usize)>),
    /// No span inside, but it could match across a morpheme edge against an unknown neighbour.
    Straddles,
    /// No span inside the form and none across either edge.
    NotOnForm,
    /// Not modelled; the reason is for the reader.
    Unknown(&'static str),
    /// A rule the grammar did not load, listed with the loader's reason.
    Listed(String),
    /// The matcher stopped on its deadline.
    Deadline,
    /// The request was cancelled while the matcher ran.
    Cancelled,
}

/// A rule's left-hand side compiled once for its stratum's table.
struct CompiledLhs {
    table: TableId,
    full: CompiledMatch,
    /// The cross-edge probes, or the reason there are none (the pattern has a boundary or anchor, or cannot be cut soundly).
    straddle: Result<StraddleProbes, &'static str>,
}

fn lhs_of(rule: &PhonRuleDef) -> &Pattern {
    match rule {
        PhonRuleDef::Rewrite(r) => &r.lhs,
        PhonRuleDef::Metathesis(r) => &r.pattern,
    }
}

fn compile_lhs(g: &Grammar, table: TableId, pattern: &Pattern) -> Option<CompiledLhs> {
    let straddle = if has_edge_marker(g, table, pattern) {
        Err("lhs_boundary")
    } else {
        compile_straddle(g, table, pattern).map_err(|_| "lhs_not_modelable")
    };
    Some(CompiledLhs {
        table,
        full: compile_match_as_engine(g, table, pattern).ok()?,
        straddle,
    })
}

/// The verdicts of every rule against every allomorph, computed on demand and remembered.
struct LhsScan<'a> {
    g: &'a Grammar,
    compiled: HashMap<(usize, usize), Option<CompiledLhs>>,
    verdicts: HashMap<(usize, usize, usize), LhsVerdict>,
    morpheme_stratum: usize,
    deadline: Instant,
    cancel: pg_fst::work::CancelFlag,
}

impl LhsScan<'_> {
    fn verdict(&mut self, form_index: usize, form: &AllomorphForm, item: &RuleItem) -> LhsVerdict {
        if let Some(reason) = &item.unlisted {
            return LhsVerdict::Listed(reason.clone());
        }
        if item.stratum < self.morpheme_stratum {
            return LhsVerdict::Unknown("stratum_precedes_morpheme");
        }
        if let Some(found) = self.verdicts.get(&(form_index, item.prule, item.stratum)) {
            return found.clone();
        }
        let g = self.g;
        let rule = &g.prules[item.prule];
        let pattern = lhs_of(rule);
        let verdict = if pattern.nodes.is_empty() {
            LhsVerdict::Unknown("empty_lhs_epenthesis")
        } else {
            let stratum_table = g.strata[item.stratum].table;
            let compiled = self
                .compiled
                .entry((item.prule, item.stratum))
                .or_insert_with(|| compile_lhs(g, stratum_table, pattern));
            match compiled {
                None => LhsVerdict::Unknown("lhs_not_modelable"),
                Some(compiled) => scan_form_with(
                    g,
                    compiled,
                    form,
                    self.deadline,
                    MATCH_WORK_PER_UNIT,
                    Some(self.cancel.clone()),
                ),
            }
        };
        self.verdicts
            .insert((form_index, item.prule, item.stratum), verdict.clone());
        verdict
    }
}

/// Withholds `notOnForm` from a rule that something before it could feed: a rule earlier in application order that is not itself `notOnForm` on the same form, or an affix that modifies stem material.
struct Feeding {
    earlier_may_apply: bool,
    modifies_stem: bool,
}

impl Feeding {
    fn new(modifies_stem: bool) -> Self {
        Feeding {
            earlier_may_apply: false,
            modifies_stem,
        }
    }

    /// The verdict of the next rule in application order; `on_morpheme` is false for a listed rule or one of an earlier stratum, which cannot feed.
    fn apply(&mut self, verdict: LhsVerdict, on_morpheme: bool) -> LhsVerdict {
        let verdict = match verdict {
            LhsVerdict::NotOnForm if self.earlier_may_apply || self.modifies_stem => {
                LhsVerdict::Unknown("may_be_fed")
            }
            other => other,
        };
        if on_morpheme && !matches!(verdict, LhsVerdict::NotOnForm) {
            self.earlier_may_apply = true;
        }
        verdict
    }
}

fn looks_like_guid(text: &str) -> bool {
    text.len() == 36
        && text.chars().enumerate().all(|(i, c)| {
            matches!(i, 8 | 13 | 18 | 23) == (c == '-') && (c == '-' || c.is_ascii_hexdigit())
        })
}

/// Runs one `effects` request; `Err` means it never ran, a limit is an `Ok` answer with `complete: false`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &EffectsRequest,
    bounds: &Bounds,
) -> Result<EffectsAnswer, ErrorBody> {
    let g = session.grammar_of(slot_idx);
    let entry_guid = request.morpheme.entry_guid.as_str();
    let msa_guid = request.morpheme.msa_guid.as_str();
    let allomorph_filter = request.morpheme.allomorph_id;
    let edges: Vec<Edge> = match &request.edges {
        None => EDGE_ORDER.to_vec(),
        Some(given) => EDGE_ORDER
            .iter()
            .copied()
            .filter(|edge| given.contains(edge))
            .collect(),
    };
    let roots_per_environment = request
        .roots_per_environment
        .map_or(DEFAULT_ROOTS_PER_ENVIRONMENT, |n| n as usize);
    let max_work = bounds.work_or(DEFAULT_MAX_WORK);
    let timeout = bounds.time_or(DEFAULT_WORD_TIMEOUT_MS);

    let resolved = resolve(g, entry_guid, msa_guid)?;
    let forms = match resolved.owner {
        ResolvedMorphemeOwner::LexicalEntry(entry) => root_forms(g, entry),
        ResolvedMorphemeOwner::MorphologicalRule(rule) => affix_forms(g, rule),
    };
    let mut forms =
        forms.map_err(|message| ErrorBody::new(ErrorCode::FormNotSegmentable, message))?;
    if let Some(wanted) = allomorph_filter {
        forms.retain(|f| f.id.0 == wanted);
        if forms.is_empty() {
            return Err(ErrorBody::new(
                ErrorCode::UnknownMorpheme,
                format!("allomorph {wanted} does not belong to the morpheme"),
            ));
        }
    }

    let items = rule_items(g);
    let started = Instant::now();
    let deadline = started + timeout;
    let morpheme_stratum = match resolved.owner {
        ResolvedMorphemeOwner::LexicalEntry(entry) => {
            g.morphemes[g.entries[entry.0 as usize].morpheme.0 as usize]
                .stratum
                .0 as usize
        }
        ResolvedMorphemeOwner::MorphologicalRule(rule) => g.mrules[rule.0 as usize]
            .morpheme()
            .map_or(0, |m| g.morphemes[m.0 as usize].stratum.0 as usize),
    };
    let mut scan = LhsScan {
        g,
        compiled: HashMap::new(),
        verdicts: HashMap::new(),
        morpheme_stratum,
        deadline,
        cancel: bounds.cancel_flag(),
    };
    let mut units = 0usize;
    let mut stop: Option<StopReason> = None;
    let mut effects = Vec::new();
    // An affix process that modifies stem material can create what a rule's target needs before the phonology runs.
    let modifies_stem = g.mrules.iter().enumerate().any(|(index, _)| {
        g.mrules[index]
            .affix_allomorphs()
            .is_some_and(|allomorphs| {
                allomorphs
                    .iter()
                    .any(|a| a.rhs.iter().any(|x| matches!(x, OutputAction::Modify(..))))
            })
    });
    'scan: for (form_index, form) in forms.iter().enumerate() {
        let mut feeding = Feeding::new(modifies_stem);
        for item in &items {
            if units >= max_work {
                stop = Some(StopReason::WorkLimit);
                break 'scan;
            }
            if bounds.is_cancelled() {
                stop = Some(StopReason::Cancelled);
                break 'scan;
            }
            if Instant::now() >= deadline {
                stop = Some(StopReason::Deadline);
                break 'scan;
            }
            let verdict = scan.verdict(form_index, form, item);
            if matches!(verdict, LhsVerdict::Deadline | LhsVerdict::Cancelled) {
                stop = Some(if matches!(verdict, LhsVerdict::Cancelled) {
                    StopReason::Cancelled
                } else {
                    StopReason::Deadline
                });
                break 'scan;
            }
            let verdict = feeding.apply(
                verdict,
                item.unlisted.is_none() && item.stratum >= morpheme_stratum,
            );
            units += 1;
            let (may_apply, reason, spans): (MayApply, &str, Option<&Vec<(usize, usize)>>) =
                match &verdict {
                    LhsVerdict::Inside(spans) => {
                        (MayApply::Unknown, "environment_unchecked", Some(spans))
                    }
                    LhsVerdict::Straddles => (MayApply::Unknown, "lhs_may_straddle_edge", None),
                    LhsVerdict::NotOnForm => (MayApply::NotOnForm, NO_LHS_MATCH, None),
                    LhsVerdict::Unknown(reason) => (MayApply::Unknown, reason, None),
                    LhsVerdict::Listed(reason) => (MayApply::Unknown, reason, None),
                    LhsVerdict::Deadline | LhsVerdict::Cancelled => unreachable!("handled above"),
                };
            for edge in &edges {
                let mut effect = Effect {
                    rule: item.rule.clone(),
                    subrule: item.subrule,
                    allomorph_id: form.id.0,
                    edge: *edge,
                    may_apply,
                    reason: reason.to_string(),
                    lhs_spans: spans.map(|spans| spans.iter().map(|(a, b)| [*a, *b]).collect()),
                    lhs: None,
                    environment: None,
                    match_pattern: None,
                    rhs: None,
                    boundary_marker: None,
                    unprintable: Vec::new(),
                    non_local: None,
                    non_local_reasons: Vec::new(),
                    output_match_pattern: None,
                    output_unprintable: Vec::new(),
                    output_may_be_altered: None,
                    output_may_be_altered_reasons: Vec::new(),
                };
                add_rule_text(&mut effect, item.text.as_ref());
                effects.push(effect);
            }
        }
    }

    let allomorphs = forms
        .iter()
        .map(|f| AllomorphEntry {
            allomorph_id: f.id.0,
            form: f.text.clone(),
            segments: f.segments.clone(),
            form_partial: f.partial,
        })
        .collect();
    Ok(EffectsAnswer {
        complete: stop.is_none(),
        stop_reason: stop,
        partial: stop.is_some(),
        morpheme: MorphemeEcho {
            entry_guid: entry_guid.to_string(),
            msa_guid: msa_guid.to_string(),
            msa_class: generate::request::format_msa_class(resolved.class),
        },
        allomorphs,
        effects,
        limits: EffectsLimits {
            max_work,
            word_timeout_ms: timeout.as_millis() as u64,
            roots_per_environment,
        },
    })
}

mod scan;
#[cfg(test)]
use scan::scan_form;
use scan::scan_form_with;

#[cfg(test)]
mod output_pattern_tests;

#[cfg(test)]
mod tests;
