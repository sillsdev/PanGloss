//! Deterministic `leipzig-uv2-v1` Tier-1 Leipzig-gloss-to-feature bridge driven directly from the bundle's [`LeipzigUv2Table`].

use std::collections::{BTreeMap, BTreeSet};

use unicode_normalization::UnicodeNormalization;

use super::format::{LeipzigUv2Table, PgBaseError, LEIPZIG_BRIDGE_VERSION};

const TAM_FEATS: &[&str] = &[
    "TENSE_PRS",
    "TENSE_PST",
    "TENSE_FUT",
    "TENSE_AOR",
    "TENSE_IMP",
    "ASP_PRF",
    "ASP_PROG",
    "ASP_HAB",
    "ASP_CONS",
    "ASP_PFV",
    "ASP_IPFV",
    "MOOD_IND",
    "MOOD_SBJV",
    "MOOD_OPT",
    "MOOD_IMP",
    "MOOD_COND",
    "MOOD_POT",
    "VF_INF",
    "VF_PTCP",
    "VF_CONV",
    "FEAT_EVID",
    "FEAT_ABIL",
    "FEAT_NECES",
];

const CASE_FEATS: &[&str] = &[
    "CASE_NOM", "CASE_ACC", "CASE_DAT", "CASE_GEN", "CASE_LOC", "CASE_ABL", "CASE_INS", "CASE_COM",
    "CASE_VOC", "CASE_PAR", "CASE_ESS", "CASE_TRA",
];

const VOICE_FEATS: &[&str] = &[
    "VOICE_ACT",
    "VOICE_PASS",
    "VOICE_MID",
    "VOICE_CAUS",
    "VOICE_APPL",
    "VOICE_STAT",
    "VOICE_REFL",
    "VOICE_RECP",
    "AV_FOC",
    "PV_FOC",
    "LV_FOC",
    "BV_FOC",
];

const CAT_DERIV_FEATS: &[&str] = &[
    "DERIV_NMLZ",
    "DERIV_ADJZ",
    "DERIV_VBZ",
    "DERIV_ADVZ",
    "DERIV_PRIV",
];

const MOD_DERIV_FEATS: &[&str] = &[
    "DERIV_DIM",
    "DERIV_AUG",
    "DERIV_REV",
    "DEG_CMP",
    "DEG_SUP",
    "FEAT_REDUP",
];

const VERBAL_CONTEXT_TOKENS: &[&str] = &[
    "PRS", "PRES", "PST", "PAST", "REAL", "FUT", "IRR", "AOR", "IMPF", "PRF", "PERF", "PROG",
    "HAB", "HABIT", "PFV", "PUNC", "COMPL", "IPFV", "DUR", "SBJV", "SUBJ", "OPT", "IMP", "IMPV",
    "PROHIB", "COND", "CTRF", "POT", "ACCID", "INF", "PTCP", "VPT", "ADN", "CONV", "CVB", "GER",
    "PASS", "CAUS", "APPL", "REFL", "RECP", "RECIP", "ACT", "MID", "STAT", "NEG", "POS", "ABIL",
    "NECES", "OBLIG", "EVID", "SM", "OM", "SBJ", "OBJ",
];

const TAM_SLOT_KEYWORDS: &[&str] = &[
    "TENSE", "ASP", "MODAL", "OPT", "IMP", "COND", "INF", "VPT", "REL", "PANGA",
];

/// Special target `MorphVocab` POS keys mapped directly to `UPOS_21` tags.
const SPECIAL_POS_TO_UPOS: &[(&str, &str)] = &[
    ("<PAD>", "PAD"),
    ("<UNK>", "UNK"),
    ("<MASK>", "UNK"),
    ("<UNPARSED>", "UNK"),
    ("<BOS>", "BOS"),
    ("<EOS>", "EOS"),
];

/// Canonical PanGloss POS label mapping matching `pangloss_u_v2._PG_POS_TO_UPOS`.
const PG_POS_TO_UPOS: &[(&str, &str)] = &[
    ("n", "NOUN"),
    ("noun", "NOUN"),
    ("kin", "NOUN"),
    ("foreign", "NOUN"),
    ("prop", "PROPN"),
    ("nprop", "PROPN"),
    ("v", "VERB"),
    ("verb", "VERB"),
    ("vdef", "VERB"),
    ("cop", "AUX"),
    ("adj", "ADJ"),
    ("adj.inv", "ADJ"),
    ("qnt", "ADJ"),
    ("qnt.inv", "ADJ"),
    ("adv", "ADV"),
    ("art", "DET"),
    ("dem", "DET"),
    ("pron", "PRON"),
    ("pro", "PRON"),
    ("pers", "PRON"),
    ("rel", "PRON"),
    ("poss", "PRON"),
    ("interrog", "PRON"),
    ("prep", "ADP"),
    ("assoc", "ADP"),
    ("pp", "ADP"),
    ("conj", "CCONJ"),
    ("conn", "SCONJ"),
    ("interj", "INTJ"),
    ("num", "NUM"),
    ("num.inv", "NUM"),
    ("num_", "NUM"),
    ("ptcl", "PART"),
    ("part", "PART"),
    ("ptc", "PART"),
    ("neg.part", "PART"),
    ("prt", "PART"),
    ("cmpl", "PART"),
    ("ltr", "X"),
];

const UORD_UNORDERED: usize = 0;
const UORD_PRE_INNER: usize = 1;
const UORD_PRE_OUTER: usize = 4;
const UORD_SUF_INNER: usize = 5;
const UORD_SUF_OUTER: usize = 8;

/// Result of parsing a single gloss string via `leipzig-uv2-v1` Tier-1 rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeipzigParseResult {
    /// Canonical `UFEAT_V2` feature names sorted by table index.
    pub feats: Vec<String>,
    /// Canonical `UFEAT_V2` feature IDs corresponding to `feats`.
    pub feat_ids: Vec<usize>,
    /// Inferred `USLOT_12` slot class name.
    pub slot_class: String,
    /// Number of mutually exclusive axes dropped due to syncretic `/` conflicts.
    pub conflicts_dropped: usize,
    /// True if the input contained a raw UUID/GUID and was rejected.
    pub skipped_guid: bool,
    /// True if any noun-class prefix or fused noun-class token was seen.
    pub is_noun_class: bool,
    /// Sorted indices into [`LeipzigUv2Table::mutex_axes`] that were dropped.
    pub dropped_axes: Vec<usize>,
}

impl LeipzigParseResult {
    fn empty() -> Self {
        Self {
            feats: Vec::new(),
            feat_ids: Vec::new(),
            slot_class: "MOD_DERIV".to_owned(),
            conflicts_dropped: 0,
            skipped_guid: false,
            is_noun_class: false,
            dropped_axes: Vec::new(),
        }
    }
}

/// Bundle-driven Tier-1 `leipzig-uv2-v1` parser and vocabulary lookup helper.
#[derive(Debug, Clone)]
pub struct LeipzigBridge {
    upos_to_id: BTreeMap<String, usize>,
    ufeat_to_id: BTreeMap<String, usize>,
    uslot_to_id: BTreeMap<String, usize>,
    atoms: BTreeMap<String, Vec<String>>,
    mutex_axes: Vec<BTreeSet<String>>,
    role_subj_tags: BTreeSet<String>,
    role_obj_tags: BTreeSet<String>,
    role_nc_prefixes: BTreeSet<String>,
    role_clitic_tags: BTreeSet<String>,
    fusion_token_map: BTreeMap<String, Vec<String>>,
    fusion_whitelist: Vec<String>,
    upos_unk_id: usize,
    uslot_mod_deriv_id: usize,
}

impl LeipzigBridge {
    /// Build and validate a [`LeipzigBridge`] from the metadata table in a `PGBASE1` bundle.
    pub fn new(table: &LeipzigUv2Table) -> Result<Self, PgBaseError> {
        if table.version != LEIPZIG_BRIDGE_VERSION {
            return Err(PgBaseError::InvalidMetadata(format!(
                "leipzig_uv2.version={:?}, expected {:?}",
                table.version, LEIPZIG_BRIDGE_VERSION
            )));
        }
        if table.atoms.is_empty() {
            return Err(PgBaseError::InvalidMetadata(
                "leipzig_uv2.atoms must be non-empty".to_owned(),
            ));
        }

        let upos_to_id = index_vocab(&table.upos_vocab, "upos_vocab")?;
        let ufeat_to_id = index_vocab(&table.ufeat_vocab, "ufeat_vocab")?;
        let uslot_to_id = index_vocab(&table.uslot_vocab, "uslot_vocab")?;
        let _uord_to_id = index_vocab(&table.uord_vocab, "uord_vocab")?;

        for (atom, feats) in &table.atoms {
            for f in feats {
                if !ufeat_to_id.contains_key(f) {
                    return Err(PgBaseError::InvalidMetadata(format!(
                        "leipzig_uv2.atoms[{atom:?}] references unknown ufeat {f:?}"
                    )));
                }
            }
        }
        for (tok, feats) in &table.fusion_token_map {
            if tok.is_empty() {
                return Err(PgBaseError::InvalidMetadata(
                    "leipzig_uv2.fusion_token_map must not contain empty keys".to_owned(),
                ));
            }
            for f in feats {
                if !ufeat_to_id.contains_key(f) {
                    return Err(PgBaseError::InvalidMetadata(format!(
                        "leipzig_uv2.fusion_token_map[{tok:?}] references unknown ufeat {f:?}"
                    )));
                }
            }
        }
        if table.role_nc_prefixes.iter().any(String::is_empty) {
            return Err(PgBaseError::InvalidMetadata(
                "leipzig_uv2.role_nc_prefixes must not contain empty entries".to_owned(),
            ));
        }

        let mut fusion_whitelist: Vec<String> = table.fusion_token_map.keys().cloned().collect();
        fusion_whitelist.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));

        let mutex_axes = table
            .mutex_axes
            .iter()
            .map(|ax| ax.iter().cloned().collect())
            .collect();

        let upos_unk_id = upos_to_id.get("UNK").copied().ok_or_else(|| {
            PgBaseError::InvalidMetadata("leipzig_uv2.upos_vocab must contain \"UNK\"".to_owned())
        })?;
        let uslot_mod_deriv_id = uslot_to_id
            .get("MOD_DERIV")
            .copied()
            .filter(|&id| id != 0)
            .ok_or_else(|| {
                PgBaseError::InvalidMetadata(
                    "leipzig_uv2.uslot_vocab must contain non-zero \"MOD_DERIV\"".to_owned(),
                )
            })?;

        Ok(Self {
            upos_to_id,
            ufeat_to_id,
            uslot_to_id,
            atoms: table.atoms.clone(),
            mutex_axes,
            role_subj_tags: table.role_subj_tags.iter().cloned().collect(),
            role_obj_tags: table.role_obj_tags.iter().cloned().collect(),
            role_nc_prefixes: table.role_nc_prefixes.iter().cloned().collect(),
            role_clitic_tags: table.role_clitic_tags.iter().cloned().collect(),
            fusion_token_map: table.fusion_token_map.clone(),
            fusion_whitelist,
            upos_unk_id,
            uslot_mod_deriv_id,
        })
    }

    /// Look up the `UPOS` integer ID for a tag name.
    pub fn upos_id(&self, tag: &str) -> Option<usize> {
        self.upos_to_id.get(tag).copied()
    }

    /// Look up the `UFEAT` integer ID for a canonical feature name.
    pub fn ufeat_id(&self, feat: &str) -> Option<usize> {
        self.ufeat_to_id.get(feat).copied()
    }

    /// Look up the `USLOT` integer ID for a slot class name.
    pub fn uslot_id(&self, slot_class: &str) -> Option<usize> {
        self.uslot_to_id.get(slot_class).copied()
    }

    /// Fallback `UPOS` ID (`UNK`).
    pub fn upos_unk_id(&self) -> usize {
        self.upos_unk_id
    }

    /// Fallback non-zero `USLOT` ID (`MOD_DERIV`).
    pub fn uslot_fallback_id(&self) -> usize {
        self.uslot_mod_deriv_id
    }

    /// Resolve a target `MorphVocab` POS key to its `UPOS_21` integer ID.
    pub fn resolve_pos_to_upos_id(&self, pos_key: &str) -> usize {
        for &(special, upos) in SPECIAL_POS_TO_UPOS {
            if pos_key == special {
                return self
                    .upos_to_id
                    .get(upos)
                    .copied()
                    .unwrap_or(self.upos_unk_id);
            }
        }
        if has_guid(pos_key) {
            return self.upos_unk_id;
        }
        let lower = pos_key.trim().to_ascii_lowercase();
        for &(raw, upos) in PG_POS_TO_UPOS {
            if lower == raw {
                return self
                    .upos_to_id
                    .get(upos)
                    .copied()
                    .unwrap_or(self.upos_unk_id);
            }
        }
        self.upos_to_id
            .get(&pos_key.to_ascii_uppercase())
            .copied()
            .unwrap_or(self.upos_unk_id)
    }

    /// Resolve a target `MorphVocab` slot key (`<slot>|<side>`) to a non-zero `USLOT_12` ID.
    pub fn resolve_slot_to_uslot_id(&self, slot_key: &str) -> usize {
        if slot_key == "<PAD>" {
            return self.uslot_to_id.get("PAD").copied().unwrap_or(0);
        }
        let name = slot_key.split('|').next().unwrap_or(slot_key);
        let sc = self.classify_slot_name(name);
        self.uslot_to_id
            .get(sc)
            .copied()
            .filter(|&id| id != 0)
            .unwrap_or(self.uslot_mod_deriv_id)
    }

    /// Classify a slot name into a `USLOT_12` class string (matching Tier-1 `leipzig_uv2.py`).
    pub fn classify_slot_name(&self, slot_name: &str) -> &'static str {
        let sn = slot_name.to_uppercase();
        if sn.is_empty() || has_guid(&sn) {
            return "MOD_DERIV";
        }
        if sn.contains("CLITIC") || sn.contains("DEIC") {
            "CLITIC"
        } else if sn.contains("CASE") {
            "CASE"
        } else if sn.contains("PASS") || sn.contains("VOICE") {
            "VALENCY"
        } else if sn.contains("NEG") {
            "POL"
        } else if sn.contains("POSS") {
            "POSS"
        } else if sn.contains("PLURAL") {
            "NUM_GEN"
        } else if sn.contains("NMLZ") || sn.contains("MA-ADJ") {
            "CAT_DERIV"
        } else if TAM_SLOT_KEYWORDS.iter().any(|k| sn.contains(k)) {
            "TAM"
        } else if sn.contains("PERSON")
            || sn.contains("PNG")
            || sn.contains("3PL")
            || sn.contains("SUBJ")
            || sn.contains("SBJ")
        {
            "AGR_SUBJ"
        } else if sn.contains("OBJ") {
            "AGR_OBJ"
        } else {
            "MOD_DERIV"
        }
    }

    /// Map `MorphVocab` `aff_ord` (`0=pad, 1..8=pre, 9..16=suf`) to `UORD_11`.
    pub fn target_ord_to_uord(ord_id: usize) -> usize {
        if ord_id == 0 {
            UORD_UNORDERED
        } else if ord_id <= 8 {
            ord_id.clamp(UORD_PRE_INNER, UORD_PRE_OUTER)
        } else {
            (UORD_SUF_INNER + (ord_id - 9)).clamp(UORD_SUF_INNER, UORD_SUF_OUTER)
        }
    }

    /// Parse one gloss string deterministically using `leipzig-uv2-v1` Tier-1 rules.
    pub fn parse_gloss(&self, gloss: &str, slot_name: &str) -> LeipzigParseResult {
        if has_guid(gloss) {
            return LeipzigParseResult {
                skipped_guid: true,
                ..LeipzigParseResult::empty()
            };
        }

        let norm: String = gloss.nfkc().collect();
        let norm = norm.trim();
        if norm.is_empty() {
            return LeipzigParseResult::empty();
        }

        let stripped = strip_parentheticals(norm);
        let cleaned = normalize_slash_spacing(&stripped);
        let clauses: Vec<&str> = cleaned
            .split(';')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .collect();
        if clauses.is_empty() {
            return LeipzigParseResult::empty();
        }

        let mut best_feats = BTreeSet::new();
        let mut best_hints = Vec::new();
        let mut best_dropped = BTreeSet::new();
        let mut best_nc = false;

        for clause in clauses {
            let (fs, sh, dropped, saw_nc) = self.parse_clause(clause);
            if !fs.is_empty() || !sh.is_empty() || !dropped.is_empty() {
                best_feats = fs;
                best_hints = sh;
                best_dropped = dropped;
                best_nc = saw_nc;
                break;
            }
        }

        let slot_class = infer_slot_class(&best_feats, &best_hints, slot_name);
        let mut pairs: Vec<(usize, String)> = best_feats
            .into_iter()
            .filter_map(|f| self.ufeat_to_id.get(&f).map(|&id| (id, f)))
            .collect();
        pairs.sort_by_key(|(id, _)| *id);

        let feat_ids = pairs.iter().map(|(id, _)| *id).collect();
        let feats = pairs.into_iter().map(|(_, f)| f).collect();
        let dropped_axes: Vec<usize> = best_dropped.into_iter().collect();

        LeipzigParseResult {
            feats,
            feat_ids,
            slot_class: slot_class.to_owned(),
            conflicts_dropped: dropped_axes.len(),
            skipped_guid: false,
            is_noun_class: best_nc,
            dropped_axes,
        }
    }

    fn parse_clause(
        &self,
        clause: &str,
    ) -> (BTreeSet<String>, Vec<&'static str>, BTreeSet<usize>, bool) {
        let raw_segs = split_delims(clause.trim());
        if raw_segs.is_empty() {
            return (BTreeSet::new(), Vec::new(), BTreeSet::new(), false);
        }

        let mut all_upper = Vec::new();
        for seg in &raw_segs {
            for alt in seg.split('/') {
                if !alt.is_empty() {
                    all_upper.push(alt.to_uppercase());
                }
            }
        }

        let has_verbal_ctx = all_upper.iter().any(|t| {
            VERBAL_CONTEXT_TOKENS.contains(&t.as_str()) || self.partition_fused_token(t).is_some()
        });
        let has_png_or_nmlz_ctx = all_upper.iter().any(|t| {
            parse_fused_png(t).is_some()
                || matches!(
                    t.as_str(),
                    "SG" | "PL" | "DU" | "1" | "2" | "3" | "NMLZ" | "NMZ" | "VN" | "ABSTR"
                )
        });

        let mut feats_out = BTreeSet::new();
        let mut slot_hints = Vec::new();
        let mut dropped_axes = BTreeSet::new();
        let mut saw_nc = false;
        let mut nc_ctx = false;
        let mut has_prior_known = false;

        for seg in raw_segs {
            if seg.contains('/') {
                let alts: Vec<&str> = seg.split('/').filter(|a| !a.is_empty()).collect();
                let mut branch_sets = Vec::with_capacity(alts.len());
                let mut seg_keep_nc = false;
                let mut branch_nc_ctx = nc_ctx || alts.iter().any(|a| self.is_nc_marker(a));

                for alt in alts {
                    let (af, sh, keep_nc) = self.parse_single_atom(
                        alt,
                        branch_nc_ctx,
                        has_verbal_ctx,
                        has_png_or_nmlz_ctx,
                        false,
                    );
                    if let Some(hint) = sh {
                        slot_hints.push(hint);
                    }
                    if keep_nc {
                        branch_nc_ctx = true;
                        seg_keep_nc = true;
                        saw_nc = true;
                    }
                    if !af.is_empty() || sh.is_some() {
                        has_prior_known = true;
                    }
                    branch_sets.push(af);
                }

                let (resolved, seg_dropped) = self.resolve_mutex_conflicts(&branch_sets);
                feats_out.extend(resolved);
                dropped_axes.extend(seg_dropped);
                nc_ctx = seg_keep_nc;
            } else {
                let (af, sh, keep_nc) = self.parse_single_atom(
                    seg,
                    nc_ctx,
                    has_verbal_ctx,
                    has_png_or_nmlz_ctx,
                    has_prior_known,
                );
                if let Some(hint) = sh {
                    slot_hints.push(hint);
                }
                let produced = !af.is_empty() || sh.is_some();
                feats_out.extend(af);
                if keep_nc {
                    saw_nc = true;
                    nc_ctx = true;
                } else {
                    nc_ctx = false;
                }
                if produced {
                    has_prior_known = true;
                }
            }
        }

        (feats_out, slot_hints, dropped_axes, saw_nc)
    }

    fn is_nc_marker(&self, tok_raw: &str) -> bool {
        let tok = tok_raw.to_uppercase();
        self.role_nc_prefixes.contains(&tok) || self.is_fused_nc(&tok)
    }

    fn is_fused_nc(&self, tok: &str) -> bool {
        for pfx in &self.role_nc_prefixes {
            if let Some(rest) = tok.strip_prefix(pfx.as_str()) {
                if is_nc_class_num(rest) {
                    return true;
                }
            }
        }
        false
    }

    fn parse_single_atom(
        &self,
        tok_raw: &str,
        in_nc_context: bool,
        has_verbal_ctx: bool,
        has_png_or_nmlz_ctx: bool,
        has_prior_known: bool,
    ) -> (BTreeSet<String>, Option<&'static str>, bool) {
        if tok_raw.is_empty() {
            return (BTreeSet::new(), None, false);
        }
        let tok = tok_raw.to_uppercase();
        if tok == "LOAN" {
            return (BTreeSet::new(), None, false);
        }

        // Ignore trailing lowercase single-letter allomorph tags (e.g. `.i`), keeping `.m/.f/.n/.q`.
        if has_prior_known {
            let mut chars = tok_raw.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if ch.is_lowercase()
                    && ch.is_alphabetic()
                    && !matches!(tok.as_str(), "M" | "F" | "N" | "Q")
                {
                    return (BTreeSet::new(), None, false);
                }
            }
        }

        // Noun-class markers (strictly slot=NUM_GEN, feats=() in Tier 1).
        if self.role_nc_prefixes.contains(&tok) || self.is_fused_nc(&tok) {
            return (BTreeSet::new(), Some("NUM_GEN"), true);
        }
        if in_nc_context && is_nc_class_num(&tok) {
            return (BTreeSet::new(), Some("NUM_GEN"), true);
        }

        // Slot-only role markers.
        if self.role_subj_tags.contains(&tok) {
            return (BTreeSet::new(), Some("AGR_SUBJ"), false);
        }
        if self.role_obj_tags.contains(&tok) {
            return (BTreeSet::new(), Some("AGR_OBJ"), false);
        }
        if self.role_clitic_tags.contains(&tok) {
            return (BTreeSet::new(), Some("CLITIC"), false);
        }

        // Fused PNG / possessive (e.g. 1SG, 3PL, 3SF, 3SH, P1SG, 1S, 3P).
        if let Some((feats, slot_hint)) = parse_fused_png(&tok) {
            return (feats, slot_hint, false);
        }

        // Context-disambiguated single tags.
        if tok == "IND" {
            let tag = if has_verbal_ctx {
                "MOOD_IND"
            } else {
                "DEF_IND"
            };
            return (single_set(tag), None, false);
        }
        if tok == "CONS" {
            let tag = if has_verbal_ctx {
                "ASP_CONS"
            } else {
                "DEF_CONS"
            };
            return (single_set(tag), None, false);
        }
        if tok == "N" {
            let fs = if has_png_or_nmlz_ctx {
                single_set("NEUT")
            } else {
                BTreeSet::new()
            };
            return (fs, None, false);
        }

        // Canonical Leipzig atom table.
        if let Some(atoms) = self.atoms.get(&tok) {
            let slot_hint = if tok == "POSS" { Some("POSS") } else { None };
            return (atoms.iter().cloned().collect(), slot_hint, false);
        }

        // Exhaustive fused TAM/polarity/mood + PNG partitioner.
        if let Some(fused) = self.partition_fused_token(&tok) {
            let feats: BTreeSet<String> = fused.into_iter().collect();
            let slot_hint = if feats.contains("POSS_YES") {
                Some("POSS")
            } else {
                None
            };
            return (feats, slot_hint, false);
        }

        (BTreeSet::new(), None, false)
    }

    fn partition_fused_token(&self, tok: &str) -> Option<Vec<String>> {
        let len = tok.len();
        if !(4..=14).contains(&len)
            || !tok.is_ascii()
            || !tok.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return None;
        }
        let mut pieces = Vec::new();
        if !self.dfs_partition(tok, 0, 0, &mut pieces) || pieces.len() < 2 {
            return None;
        }
        let mut out = Vec::new();
        for piece in pieces {
            if let Some(feats) = self.fusion_token_map.get(piece) {
                out.extend(feats.iter().cloned());
            }
        }
        Some(out)
    }

    fn dfs_partition<'a>(
        &'a self,
        tok: &str,
        pos: usize,
        used: usize,
        out: &mut Vec<&'a str>,
    ) -> bool {
        if pos == tok.len() {
            return true;
        }
        if used >= 3 {
            return false;
        }
        let tail = &tok[pos..];
        for piece in &self.fusion_whitelist {
            if tail.starts_with(piece.as_str()) {
                out.push(piece.as_str());
                if self.dfs_partition(tok, pos + piece.len(), used + 1, out) {
                    return true;
                }
                out.pop();
            }
        }
        false
    }

    fn resolve_mutex_conflicts(
        &self,
        branch_sets: &[BTreeSet<String>],
    ) -> (BTreeSet<String>, BTreeSet<usize>) {
        if branch_sets.is_empty() {
            return (BTreeSet::new(), BTreeSet::new());
        }
        let mut union = BTreeSet::new();
        for set in branch_sets {
            union.extend(set.iter().cloned());
        }
        if branch_sets.len() == 1 {
            return (union, BTreeSet::new());
        }
        let mut dropped = BTreeSet::new();
        for (idx, axis) in self.mutex_axes.iter().enumerate() {
            let count = axis.iter().filter(|f| union.contains(*f)).count();
            if count >= 2 {
                for f in axis {
                    union.remove(f);
                }
                dropped.insert(idx);
            }
        }
        (union, dropped)
    }
}

fn index_vocab(vocab: &[String], field: &str) -> Result<BTreeMap<String, usize>, PgBaseError> {
    let mut map = BTreeMap::new();
    for (idx, item) in vocab.iter().enumerate() {
        if map.insert(item.clone(), idx).is_some() {
            return Err(PgBaseError::InvalidMetadata(format!(
                "duplicate entry {item:?} in leipzig_uv2.{field}"
            )));
        }
    }
    Ok(map)
}

fn single_set(tag: &str) -> BTreeSet<String> {
    let mut s = BTreeSet::new();
    s.insert(tag.to_owned());
    s
}

/// Return `true` if `text` contains a raw UUID/GUID substring (`8-4-4-4-12` hex).
pub fn has_guid(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 36 {
        return false;
    }
    for i in 0..=(b.len() - 36) {
        let w = &b[i..i + 36];
        if w[8] == b'-'
            && w[13] == b'-'
            && w[18] == b'-'
            && w[23] == b'-'
            && is_hex_slice(&w[0..8])
            && is_hex_slice(&w[9..13])
            && is_hex_slice(&w[14..18])
            && is_hex_slice(&w[19..23])
            && is_hex_slice(&w[24..36])
        {
            return true;
        }
    }
    false
}

#[inline]
fn is_hex_slice(s: &[u8]) -> bool {
    s.iter().all(u8::is_ascii_hexdigit)
}

fn strip_parentheticals(text: &str) -> String {
    let mut cur = text.to_owned();
    loop {
        let nxt = strip_innermost_parens_once(&cur);
        let trimmed = nxt.trim().to_owned();
        if trimmed == cur {
            break;
        }
        cur = trimmed;
    }
    if !cur.is_empty() {
        return cur;
    }
    let fallback: String = text
        .chars()
        .map(|c| match c {
            '[' | ']' | '(' | ')' => ' ',
            other => other,
        })
        .collect();
    fallback.trim().to_owned()
}

fn strip_innermost_parens_once(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (_, ch) = chars[i];
        if ch == '(' || ch == '[' {
            let close = if ch == '(' { ')' } else { ']' };
            let mut j = i + 1;
            let mut found = None;
            while j < chars.len() {
                let (_, c2) = chars[j];
                if c2 == ch {
                    break;
                }
                if c2 == close {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(end_idx) = found {
                i = end_idx + 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn normalize_slash_spacing(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_ws = String::new();
    let mut after_slash = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !after_slash {
                pending_ws.push(ch);
            }
        } else if ch == '/' {
            pending_ws.clear();
            out.push('/');
            after_slash = true;
        } else {
            if !after_slash && !pending_ws.is_empty() {
                out.push_str(&pending_ws);
                pending_ws.clear();
            }
            after_slash = false;
            out.push(ch);
        }
    }
    if !after_slash && !pending_ws.is_empty() {
        out.push_str(&pending_ws);
    }
    out
}

fn split_delims(s: &str) -> Vec<&str> {
    s.split(|c: char| matches!(c, '.' | '-' | '_' | ':' | '+' | ',') || c.is_whitespace())
        .filter(|seg| !seg.is_empty())
        .collect()
}

fn is_nc_class_num(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return false;
    }
    i == b.len() || (i + 1 == b.len() && b[i].is_ascii_uppercase())
}

fn parse_fused_png(tok: &str) -> Option<(BTreeSet<String>, Option<&'static str>)> {
    let (poss, rest) = if let Some(r) = tok.strip_prefix('P') {
        (true, r)
    } else {
        (false, tok)
    };
    let mut chars = rest.chars();
    let pers = chars.next()?;
    if !matches!(pers, '1' | '2' | '3') {
        return None;
    }
    let tail = chars.as_str();
    for (num_lit, num_feat) in [
        ("SG", "NUM_SG"),
        ("PL", "NUM_PL"),
        ("DU", "NUM_DU"),
        ("S", "NUM_SG"),
        ("P", "NUM_PL"),
    ] {
        if let Some(gend_raw) = tail.strip_prefix(num_lit) {
            let gend_feat = match gend_raw {
                "" => None,
                "M" => Some("MASC"),
                "F" => Some("FEM"),
                "N" => Some("NEUT"),
                "H" | "HUM" => Some("HUM"),
                "ANIM" => Some("ANIM"),
                "INAN" => Some("INAN"),
                "INCL" => Some("PERS_INCL"),
                "EXCL" => Some("PERS_EXCL"),
                _ => continue,
            };
            let mut feats = BTreeSet::new();
            feats.insert(format!("PERS_{pers}"));
            feats.insert(num_feat.to_owned());
            let mut slot_hint = None;
            if poss {
                feats.insert("POSS_YES".to_owned());
                slot_hint = Some("POSS");
            }
            if let Some(g) = gend_feat {
                feats.insert(g.to_owned());
            }
            return Some((feats, slot_hint));
        }
    }
    None
}

fn infer_slot_class(
    feats: &BTreeSet<String>,
    slot_hints: &[&'static str],
    slot_name: &str,
) -> &'static str {
    for preferred in ["AGR_SUBJ", "AGR_OBJ", "POSS", "NUM_GEN", "CLITIC"] {
        if slot_hints.contains(&preferred) {
            return preferred;
        }
    }
    if !slot_name.is_empty() && !has_guid(slot_name) {
        let sn = slot_name.to_uppercase();
        if sn.contains("CASE") {
            return "CASE";
        }
        if sn.contains("PASS") || sn.contains("VOICE") {
            return "VALENCY";
        }
        if sn.contains("POSS") {
            return "POSS";
        }
        if sn.contains("CLITIC") || sn.contains("DEIC") {
            return "CLITIC";
        }
    }
    if has_any(feats, VOICE_FEATS) {
        return "VALENCY";
    }
    if has_any(feats, CAT_DERIV_FEATS) {
        return "CAT_DERIV";
    }
    if feats.contains("POSS_YES") {
        return "POSS";
    }
    if has_any(feats, CASE_FEATS) {
        return "CASE";
    }
    if has_any(feats, TAM_FEATS) {
        return "TAM";
    }
    if feats.contains("POL_NEG") || feats.contains("POL_POS") {
        return "POL";
    }
    if has_any(feats, &["PERS_1", "PERS_2", "PERS_3"]) {
        return "AGR_SUBJ";
    }
    if has_any(
        feats,
        &[
            "NUM_SG", "NUM_DU", "NUM_PL", "MASC", "FEM", "NEUT", "ANIM", "INAN", "HUM",
        ],
    ) {
        return "NUM_GEN";
    }
    if has_any(feats, MOD_DERIV_FEATS) {
        return "MOD_DERIV";
    }
    "MOD_DERIV"
}

fn has_any(set: &BTreeSet<String>, needles: &[&str]) -> bool {
    needles.iter().any(|n| set.contains(*n))
}
