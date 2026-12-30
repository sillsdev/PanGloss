//! Word -> `Shape` segmentation (plan §5.2, §8 layer 1 segmentation gate).
//!
//! Ports C# `CharacterDefinitionTable.GetShapeNodes`/`Segment` (`CharacterDefinitionTable.cs:
//! 108-240`). `segment` is `allowPattern = false`, used everywhere *except* one call site.
//! `segment_with_patterns` is `allowPattern = true` (natural-class references `[Seg]`, optional
//! groups `([Seg])`, Kleene star `[Seg]*`), and per a grep-trace of every `new Segments(table,
//! str, ...)` call site in `XmlLanguageLoader.cs`, **exactly one** caller passes `allowPattern =
//! true`: `LoadRootAllomorph` (`cs:501`) — i.e. plain lexicon **root-allomorph** shapes. Every
//! rule/environment `<Segments>`/`<PhoneticShape>` (`LoadPatternNodes`, `LoadMorphologicalRhs`,
//! affix-allomorph shapes) uses the 2-argument (`allowPattern = false`) form. An earlier version
//! of this doc comment asserted the *opposite* (pattern syntax reached only from rule/environment
//! parsing, never plain word segmentation) — that was backwards; corrected per phase-2 audit C
//! finding N3, which also ports `segment_with_patterns` itself (this file previously had no
//! pattern-language implementation at all, so a root-allomorph `<PhoneticShape>` containing a
//! literal-non-matching `[`, `(`, or `*` would error out of `segment()` and the whole allomorph
//! would be silently dropped by the caller's `is_droppable` handling).

use pg_shape::{CdBits, CdSet, Shape, ShapeBuilder};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

use crate::chardef::{CharDefId, CharDefKind, CharDefTable};
use crate::model::{NaturalClass, NaturalClassKind};
use crate::nfd::{canonical_combining_class, is_nfd, nfd};

/// A word could not be segmented against a `CharDefTable` — no character definition matches at
/// `position`. Mirrors C# `InvalidShapeException`.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("cannot segment {word:?}: no character definition matches at position {position}")]
pub struct InvalidShape {
    pub word: String,
    /// Error position **in the original (un-normalized) word's `char` index space** — see the
    /// remap note below. This is the position `GetShapeNodes` reports, not a byte offset.
    pub position: usize,
}

/// Segment `word` into a `Shape` via greedy longest-match against `table`, matching C#
/// `CharacterDefinitionTable.Segment(str, allowPattern: false)`.
///
/// Algorithm: NFD-normalize `word`; walk left to right; at each position try substring lengths
/// from longest-remaining down to 1 and take the first that matches an entry in `table`'s
/// segmentation lookup (segments and boundaries share one lookup, disambiguated by
/// `CharDefKind` on the match). A `pg_shape::NodeKind::Boundary` match becomes an optional
/// node (`ShapeBuilder::push_boundary`); everything else is a plain segment node.
///
/// # Error-position remap (judgment call — see module docs)
/// C#'s `GetShapeNodes` computes the failure index `i` in the *normalized* (NFD) string's index
/// space, then, **only if the original string was not already NFD**, remaps it back towards the
/// original string's coordinates via `normalized.Substring(0, i).Normalize().Length` — i.e.
/// re-composing (NFC, the default `.Normalize()` overload) the NFD prefix and taking *its*
/// length. This is a heuristic (it assumes the original string was already composed/NFC, so
/// recomposing the NFD prefix recovers the original length) which C# itself only applies as a
/// best-effort default. This port replicates the identical formula, substituting `char` count for
/// C#'s UTF-16 code-unit count — an exact substitution for all Latin/Ethiopic/BMP text (verified:
/// none of the three reference grammars' character definitions or corpus words contain
/// non-BMP scalars), documented here as the one place the port isn't unit-for-unit identical to
/// the CLR by construction.
#[cfg(test)]
pub(crate) fn segment_reference(table: &CharDefTable, word: &str) -> Result<Shape, InvalidShape> {
    let normalized = nfd(word);
    let chars: Vec<char> = normalized.chars().collect();
    let mut builder = ShapeBuilder::with_interior_capacity(chars.len());

    let mut i = 0usize;
    while i < chars.len() {
        let mut matched = false;
        for j in (1..=(chars.len() - i)).rev() {
            let candidate: String = chars[i..i + j].iter().collect();
            if let Some(char_def_id) = table.lookup_nfd(&candidate) {
                let cd = table.get(char_def_id);
                match cd.kind() {
                    CharDefKind::Segment => builder.push_segment(char_def_id.0),
                    CharDefKind::Boundary => builder.push_boundary(char_def_id.0),
                }
                i += j;
                matched = true;
                break;
            }
        }
        if !matched {
            if combining_at(&normalized, &char_offsets(&normalized, chars.len()), i) {
                let offs = char_offsets(&normalized, chars.len());
                if let Some(shape) =
                    segment_avoiding_combining_split(table, &normalized, &offs, false)
                {
                    return Ok(shape);
                }
            }
            let position = remap_error_position(word, &chars, i);
            return Err(InvalidShape {
                word: word.to_string(),
                position,
            });
        }
    }

    Ok(builder.finish())
}

/// Segment `word` against `table`, consulting **only** `Segment`-kind character definitions —
/// never a boundary, real (a project-authored marker like `+`/`#`) or synthetic (the two
/// HCLoader always appends when building the character table, `compile/chardef.rs::build`: the
/// `^0`/`*0`/`&0`/`∅` null boundary and the `.` space-replacement boundary).
///
/// This mirrors `PhonEnvRecognizer`'s grammar, whose "segment" terminal set is
/// `PhPhonData.AllPhonemes()` (`OverridesLing_Lex.cs:6846-6862`): it walks only
/// `PhonemeSetsOS[].PhonemesOC[].CodesOS[]` — the project's declared phoneme inventory — and
/// never includes a `BoundaryMarker`, let alone a boundary HCLoader synthesizes internally after
/// the fact. A literal (non-`#`/`[...]`/`(...)`）text token inside an environment string
/// (`nodes_from_tokens`'s call site, both for real LHS-pattern building and for
/// `compile::environment::validate_environment`'s upfront dry run) must therefore fail
/// to recognize such a token even when it happens to collide with a boundary's representation —
/// e.g. Sena 3's `/ o ... _` environment (guid `6f252993`, on the "separado" affix rule's `ok`
/// allomorph): every table always carries the synthetic `.` boundary, so plain `segment` happily
/// parses the literal `...` token as three optional boundary nodes, but no *phoneme* named `.`
/// exists, so FieldWorks' own recognizer rejects this environment outright (an "Unrecognized
/// phoneme" syntax error) and HCLoader falls back to treating the environment as blank/absent.
/// Using `segment` here was a confirmed bug: it accepted this environment as valid literal
/// context and embedded a bogus `SEG[...]` node straight into the rule's LHS pattern, something
/// legacy's loader never does for any grammar.
#[cfg(test)]
pub(crate) fn segment_phonemes_only_reference(
    table: &CharDefTable,
    word: &str,
) -> Result<Shape, InvalidShape> {
    let normalized = nfd(word);
    let chars: Vec<char> = normalized.chars().collect();
    let mut builder = ShapeBuilder::with_interior_capacity(chars.len());

    let mut i = 0usize;
    while i < chars.len() {
        let mut matched = false;
        for j in (1..=(chars.len() - i)).rev() {
            let candidate: String = chars[i..i + j].iter().collect();
            if let Some(char_def_id) = table.lookup_nfd(&candidate) {
                let cd = table.get(char_def_id);
                if cd.kind() != CharDefKind::Segment {
                    continue;
                }
                builder.push_segment(char_def_id.0);
                i += j;
                matched = true;
                break;
            }
        }
        if !matched {
            if combining_at(&normalized, &char_offsets(&normalized, chars.len()), i) {
                let offs = char_offsets(&normalized, chars.len());
                if let Some(shape) =
                    segment_avoiding_combining_split(table, &normalized, &offs, true)
                {
                    return Ok(shape);
                }
            }
            let position = remap_error_position(word, &chars, i);
            return Err(InvalidShape {
                word: word.to_string(),
                position,
            });
        }
    }

    Ok(builder.finish())
}

/// NFD form of `word`, borrowed when it already is NFD.
fn nfd_cow(word: &str) -> std::borrow::Cow<'_, str> {
    if is_nfd(word) {
        std::borrow::Cow::Borrowed(word)
    } else {
        std::borrow::Cow::Owned(nfd(word))
    }
}

/// Byte offset of every char boundary of `s`, plus its length (`chars + 1` entries).
fn char_offsets(s: &str, chars: usize) -> Vec<usize> {
    let mut offs = Vec::with_capacity(chars + 1);
    offs.extend(s.char_indices().map(|(b, _)| b));
    offs.push(s.len());
    offs
}

/// The longest table representation starting at char `i` (greedy longest-match), comparing slices of `norm` and never trying a candidate longer than any representation in the table. `segments_only` skips matches whose char def is not a `Segment` and keeps trying shorter ones.
#[inline]
fn longest_match(
    table: &CharDefTable,
    norm: &str,
    offs: &[usize],
    i: usize,
    segments_only: bool,
) -> Option<(CharDefId, usize)> {
    let n = offs.len() - 1;
    let longest = (n - i).min(table.max_rep_chars());
    for j in (1..=longest).rev() {
        if let Some(id) = table.lookup_nfd(&norm[offs[i]..offs[i + j]]) {
            if segments_only && table.get(id).kind() != CharDefKind::Segment {
                continue;
            }
            return Some((id, j));
        }
    }
    None
}

#[inline]
fn is_combining(c: char) -> bool {
    canonical_combining_class(c) != 0
}

#[inline]
fn combining_at(norm: &str, offs: &[usize], idx: usize) -> bool {
    let Some(&byte) = offs.get(idx).and_then(|&b| norm.as_bytes().get(b)) else {
        return false;
    };
    byte >= 0x80 && norm[offs[idx]..].chars().next().is_some_and(is_combining)
}

#[inline]
fn push_chardef(builder: &mut ShapeBuilder, table: &CharDefTable, id: CharDefId) {
    match table.get(id).kind() {
        CharDefKind::Segment => builder.push_segment(id.0),
        CharDefKind::Boundary => builder.push_boundary(id.0),
    }
}

/// Reuses dead suffix states across failed attempts within the same combining-mark run.
struct CombiningDead {
    base: usize,
    target: usize,
    marks: Vec<bool>,
}

impl CombiningDead {
    fn for_run(&mut self, i: usize, target: usize, n: usize) {
        if self.target != target || i < self.base || self.marks.len() < n - self.base {
            self.base = i;
            self.target = target;
            self.marks.clear();
            self.marks.resize(n - i, false);
        }
    }

    #[inline]
    fn is_dead(&self, idx: usize) -> bool {
        self.marks[idx - self.base]
    }

    #[inline]
    fn mark_dead(&mut self, idx: usize) {
        self.marks[idx - self.base] = true;
    }
}

/// Extends `out` iteratively from `start` through the combining-mark run ending at `target`.
#[allow(clippy::too_many_arguments)]
fn resolve_combining_cluster(
    table: &CharDefTable,
    norm: &str,
    offs: &[usize],
    start: usize,
    target: usize,
    segments_only: bool,
    dead: &mut CombiningDead,
    out: &mut Vec<(CharDefId, usize)>,
) -> bool {
    let n = offs.len() - 1;
    let initial_len = out.len();
    let max_rep = table.max_rep_chars();
    let mut stack = vec![(start, (n - start).min(max_rep))];
    while let Some((i, next_j)) = stack.last_mut() {
        let i = *i;
        if i >= target && !combining_at(norm, offs, i) {
            return true;
        }
        if i >= n || dead.is_dead(i) {
            stack.pop();
            if out.len() > initial_len {
                out.pop();
            }
            continue;
        }
        let mut pushed = false;
        while *next_j > 0 {
            let j = *next_j;
            *next_j -= 1;
            let Some(id) = table.lookup_nfd(&norm[offs[i]..offs[i + j]]) else {
                continue;
            };
            if segments_only && table.get(id).kind() != CharDefKind::Segment {
                continue;
            }
            out.push((id, j));
            let ni = i + j;
            stack.push((ni, (n - ni).min(max_rep)));
            pushed = true;
            break;
        }
        if !pushed {
            dead.mark_dead(i);
            stack.pop();
            if out.len() > initial_len {
                out.pop();
            }
        }
    }
    false
}

/// Tries the greedy match first so standalone combining-mark phonemes keep longest-match, then shorter prefixes.
#[allow(clippy::too_many_arguments)]
fn resolve_from_first(
    table: &CharDefTable,
    norm: &str,
    offs: &[usize],
    i: usize,
    first_id: CharDefId,
    first_len: usize,
    segments_only: bool,
    dead_cache: &mut Option<CombiningDead>,
) -> Option<Vec<(CharDefId, usize)>> {
    let mut target = i + first_len + 1;
    while combining_at(norm, offs, target) {
        target += 1;
    }
    let n = offs.len() - 1;
    let dead = dead_cache.get_or_insert_with(|| CombiningDead {
        base: i,
        target,
        marks: Vec::new(),
    });
    dead.for_run(i, target, n);
    let mut out = Vec::new();
    out.push((first_id, first_len));
    if resolve_combining_cluster(
        table,
        norm,
        offs,
        i + first_len,
        target,
        segments_only,
        dead,
        &mut out,
    ) {
        return Some(out);
    }
    out.pop();
    for k in (1..first_len).rev() {
        let Some(alt_id) = table.lookup_nfd(&norm[offs[i]..offs[i + k]]) else {
            continue;
        };
        if segments_only && table.get(alt_id).kind() != CharDefKind::Segment {
            continue;
        }
        out.push((alt_id, k));
        if resolve_combining_cluster(
            table,
            norm,
            offs,
            i + k,
            target,
            segments_only,
            dead,
            &mut out,
        ) {
            return Some(out);
        }
        out.pop();
    }
    None
}

/// Re-segments `norm` while backtracking across any match that would strand a following combining mark.
fn segment_avoiding_combining_split(
    table: &CharDefTable,
    norm: &str,
    offs: &[usize],
    segments_only: bool,
) -> Option<Shape> {
    let nchars = offs.len() - 1;
    let mut builder = ShapeBuilder::with_interior_capacity(nchars);
    let mut dead_cache = None;
    let mut i = 0usize;
    while i < nchars {
        let (id, j) = longest_match(table, norm, offs, i, segments_only)?;
        if combining_at(norm, offs, i + j) {
            let run =
                resolve_from_first(table, norm, offs, i, id, j, segments_only, &mut dead_cache)?;
            for (rid, rlen) in run {
                push_chardef(&mut builder, table, rid);
                i += rlen;
            }
            continue;
        }
        push_chardef(&mut builder, table, id);
        i += j;
    }
    Some(builder.finish())
}

/// One unit of a word's reading: the character definition the engine matched, or `None` for a character no definition covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentUnit {
    pub id: Option<CharDefId>,
    /// The unit's text in NFD, with the word's case.
    pub text: String,
}

/// The units of `word` as `segment` reads it (NFD, case-sensitive greedy longest match with combining-mark backtracking when a match would strand a mark, segments and boundaries in one lookup), except that a character no definition covers becomes a one-character unit with no id instead of an error. For callers that must read a misspelling the way the parser would, such as the spelling candidate generator. Unlike `segment` it allocates (the offsets table, one `String` per unit), so it is for candidate generation, not the load path.
pub fn segment_units(table: &CharDefTable, word: &str) -> Vec<SegmentUnit> {
    let normalized = nfd_cow(word);
    let nchars = normalized.chars().count();
    let offs = char_offsets(&normalized, nchars);
    let mut units = Vec::new();
    let mut dead_cache = None;
    let mut i = 0;
    while i < nchars {
        match longest_match(table, &normalized, &offs, i, false) {
            Some((id, len)) => {
                if combining_at(&normalized, &offs, i + len) {
                    if let Some(run) = resolve_from_first(
                        table,
                        &normalized,
                        &offs,
                        i,
                        id,
                        len,
                        false,
                        &mut dead_cache,
                    ) {
                        for (rid, rlen) in run {
                            units.push(SegmentUnit {
                                id: Some(rid),
                                text: normalized[offs[i]..offs[i + rlen]].to_string(),
                            });
                            i += rlen;
                        }
                        continue;
                    }
                }
                units.push(SegmentUnit {
                    id: Some(id),
                    text: normalized[offs[i]..offs[i + len]].to_string(),
                });
                i += len;
            }
            None => {
                units.push(SegmentUnit {
                    id: None,
                    text: normalized[offs[i]..offs[i + 1]].to_string(),
                });
                i += 1;
            }
        }
    }
    units
}

/// Allocation-free, length-bounded `segment_reference`: same shapes and errors, no `String` per candidate.
pub fn segment(table: &CharDefTable, word: &str) -> Result<Shape, InvalidShape> {
    segment_fast(table, word, false)
}

/// Allocation-free, length-bounded `segment_phonemes_only_reference`: same shapes and errors.
pub fn segment_phonemes_only(table: &CharDefTable, word: &str) -> Result<Shape, InvalidShape> {
    segment_fast(table, word, true)
}

fn segment_fast(
    table: &CharDefTable,
    word: &str,
    segments_only: bool,
) -> Result<Shape, InvalidShape> {
    let normalized = nfd_cow(word);
    let nchars = normalized.chars().count();
    let offs = char_offsets(&normalized, nchars);
    let mut builder = ShapeBuilder::with_interior_capacity(nchars);
    let mut i = 0usize;
    while i < nchars {
        let Some((id, j)) = longest_match(table, &normalized, &offs, i, segments_only) else {
            // Only backtrack when the failed character is a combining mark to preserve greedy errors elsewhere.
            if combining_at(&normalized, &offs, i) {
                if let Some(shape) =
                    segment_avoiding_combining_split(table, &normalized, &offs, segments_only)
                {
                    return Ok(shape);
                }
            }
            let chars: Vec<char> = normalized.chars().collect();
            let position = remap_error_position(word, &chars, i);
            return Err(InvalidShape {
                word: word.to_string(),
                position,
            });
        };
        push_chardef(&mut builder, table, id);
        i += j;
    }
    Ok(builder.finish())
}

/// Segment `word` into a `Shape` via greedy longest-match, falling back to the HC pattern
/// language at any position where no literal character-definition substring matches (C#
/// `CharacterDefinitionTable.Segment(str, allowPattern: true)`/`GetShapeNodes`,
/// `CharacterDefinitionTable.cs:108-219`) — used **only** by `load_root_allomorph` (see this
/// module's doc comment; finding N3).
///
/// Pattern syntax, checked only when the literal match at the current position fails:
/// - `[ClassName]` — a bracketed reference to a natural class **by its `<Name>` text**, NOT its
///   XML `id` (C# `LoadNaturalClass` keys `_naturalClassLookup` by `nc.Name = (string)
///   natClassElem.Element("Name")`, `XmlLanguageLoader.cs:704,713,719`, a different key than
///   `SimpleContext@naturalClass`'s `id`-based lookup elsewhere in this crate — easy to
///   mis-port). Produces a `NO_CHAR_DEF` segment node whose `CdSet` is the class's real member
///   set (this port's Tier-1 #3 convention for an abstract/natural-class-only node, in place of
///   C#'s lazy `IsUnifiable`-at-render-time `FeatureStruct` reference).
/// - `([ClassName])` — the class reference is optional (C# `Annotation.Optional = true` on the
///   node just pushed). Only fires when *exactly one* node was pushed since the `(` was seen
///   (C#: `nodesList.Count == optionalCount + 1`); a malformed `([C][V])` (two nodes before the
///   `)`) falls through to the same "no match" failure as an unrecognized character.
/// - `[ClassName]*` — Kleene star: the class reference is optional **and** iterative (C#
///   `Annotation.Optional = true; SetIterative(true)`). Only recognized when the character
///   immediately before the `*` is a literal `]` (C#'s literal `normalized[i-1] == ']'` check —
///   note this means `*` after `([ClassName])`'s `)` does *not* trigger Kleene star, matching C#
///   exactly, not a semantic "was the last node a class" check).
///
/// An unclosed `(` (EOF while `optional` is still set) or any other unrecognized character fails
/// at that position, exactly like `segment`'s literal-only failure.
pub fn segment_with_patterns(
    table: &CharDefTable,
    natural_classes: &[NaturalClass],
    word: &str,
) -> Result<Shape, InvalidShape> {
    let normalized = nfd_cow(word);
    let chars: Vec<char> = normalized.chars().collect();
    let offs = char_offsets(&normalized, chars.len());
    let mut builder = ShapeBuilder::with_interior_capacity(chars.len());

    let mut optional = false;
    let mut optional_pos = 0usize;
    // Interior node count at the moment `(` was seen -- C#'s `optionalCount = nodesList.Count`.
    let mut optional_count = 0usize;
    let mut dead_cache = None;

    let mut i = 0usize;
    while i < chars.len() {
        if let Some((char_def_id, j)) = longest_match(table, &normalized, &offs, i, false) {
            if combining_at(&normalized, &offs, i + j) {
                if let Some(run) = resolve_from_first(
                    table,
                    &normalized,
                    &offs,
                    i,
                    char_def_id,
                    j,
                    false,
                    &mut dead_cache,
                ) {
                    for (rid, rlen) in run {
                        push_chardef(&mut builder, table, rid);
                        i += rlen;
                    }
                    continue;
                }
            }
            push_chardef(&mut builder, table, char_def_id);
            i += j;
            continue;
        }

        // Pattern language (only consulted once the literal match above has failed at `i`).
        let c = chars[i];
        let mut consumed_pattern = false;
        if c == '[' {
            if let Some(close) = chars[i..]
                .iter()
                .position(|&ch| ch == ']')
                .map(|off| i + off)
            {
                let class_name: String = chars[i + 1..close].iter().collect();
                if let Some(nc) = natural_classes
                    .iter()
                    .find(|nc| nc.name.as_deref() == Some(class_name.as_str()))
                {
                    let cd_set = nat_class_cd_set(table, nc);
                    builder.push_segment_with_lanes_and_set(&[], cd_set);
                    i = close + 1;
                    consumed_pattern = true;
                }
            }
        } else if c == '(' {
            if i + 1 < chars.len() && chars[i + 1] == '[' {
                optional = true;
                optional_pos = i;
                optional_count = builder.interior_len();
                i += 1;
                consumed_pattern = true;
            }
        } else if c == ')' {
            if optional && builder.interior_len() == optional_count + 1 {
                builder.set_last_flags(pg_shape::NodeFlags::OPTIONAL);
                optional = false;
                i += 1;
                consumed_pattern = true;
            }
        } else if c == '*' && i > 0 && chars[i - 1] == ']' {
            builder.set_last_flags(pg_shape::NodeFlags::OPTIONAL | pg_shape::NodeFlags::ITERATIVE);
            i += 1;
            consumed_pattern = true;
        }

        if !consumed_pattern {
            let position = remap_error_position(word, &chars, i);
            return Err(InvalidShape {
                word: word.to_string(),
                position,
            });
        }
    }

    if optional {
        // The open parenthesis never got closed (C#: `nodes = null; errorPos = optionalPos;`).
        let position = remap_error_position(word, &chars, optional_pos);
        return Err(InvalidShape {
            word: word.to_string(),
            position,
        });
    }

    Ok(builder.finish())
}

/// The char-def-set a `[ClassName]` pattern reference carries: a `Segments`-kind class is exactly its member list; a `Feature`-kind class is every segment whose lanes satisfy every pinned constraint.
pub fn nat_class_cd_set(table: &CharDefTable, nc: &NaturalClass) -> CdSet {
    let pairs = match &nc.kind {
        NaturalClassKind::Feature(pairs) | NaturalClassKind::SharedFeatures { pairs, .. } => {
            pairs.as_slice()
        }
        NaturalClassKind::Segments(_) => &[],
    };
    nat_class_cd_set_with_constraints(table, nc, pairs)
}

/// Resolves membership using the owner's eligibility decision and effective feature constraints.
/// Callers may omit alpha-variable-governed constraints without widening eligibility.
pub fn nat_class_cd_set_with_constraints(
    table: &CharDefTable,
    nc: &NaturalClass,
    pairs: &[(crate::featsys::FlatIndex, pg_featstruct::SymbolBits)],
) -> CdSet {
    let eligible = crate::membership::class_bits(nc, table.type_feature());
    match &nc.kind {
        NaturalClassKind::Segments(segs) => CdSet::Members(CdBits::from_ids(
            segs.iter()
                .filter(|id| table.get(**id).membership_bits() & eligible != 0)
                .map(|cd| cd.0),
        )),
        NaturalClassKind::Feature(_) | NaturalClassKind::SharedFeatures { .. } => {
            let mut members = Vec::new();
            let mut all = true;
            for (id, cd) in table.iter() {
                if cd.kind() != CharDefKind::Segment {
                    continue;
                }
                let lanes = cd.matching_lanes();
                if cd.membership_bits() & eligible != 0
                    && pairs
                        .iter()
                        .all(|&(f, bits)| lanes[f.0 as usize] & bits.0 != 0)
                {
                    members.push(id.0);
                } else {
                    all = false;
                }
            }
            if all {
                CdSet::Unrestricted
            } else {
                CdSet::Members(CdBits::from_ids(members))
            }
        }
    }
}

/// Character definitions included by the same compiled-class decision used by pattern matching.
pub fn nat_class_member_ids(table: &CharDefTable, nc: &NaturalClass) -> Vec<CharDefId> {
    let members = nat_class_cd_set(table, nc);
    table
        .iter()
        .filter_map(|(id, definition)| match &members {
            CdSet::Unrestricted => (definition.kind() == CharDefKind::Segment).then_some(id),
            CdSet::Members(bits) => bits.contains(id.0).then_some(id),
        })
        .collect()
}

/// Port of `GetShapeNodes`' `errorPos` remap (see `segment`'s doc comment for the rationale).
fn remap_error_position(original_word: &str, normalized_chars: &[char], i: usize) -> usize {
    if is_nfd(original_word) {
        return i;
    }
    let prefix: String = normalized_chars[..i].iter().collect();
    let recomposed: String = prefix.nfc().collect();
    recomposed.chars().count()
}

#[cfg(test)]
mod tests;
