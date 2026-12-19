//! Strict, bounded little-endian binary decoder for `CascadeLayers`.

use std::collections::BTreeMap;
use std::sync::Arc;

use pg_grammar::model::PRuleId;

use super::{CodecError, DecodeLimits, CASCADE_CODEC_VERSION, MAGIC, MAX_SITES_DEPTH};
use crate::layer::{Input, NState, NfaLayer, Output, TableArc, Tag, Token, TokenSet, NO_IMAGE};
use crate::stack::{CascadeLayers, PhonologyLayer};

const MIN_ARC_BYTES: usize = 15;
const MIN_STATE_BYTES: usize = 13;
const MIN_LAYER_BYTES: usize = 26 + MIN_STATE_BYTES;

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], CodecError> {
        let end = self.pos.checked_add(len).ok_or(CodecError::Truncated)?;
        if end > self.bytes.len() {
            return Err(CodecError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, CodecError> {
        Ok(self.take(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, CodecError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(CodecError::InvalidBool(other)),
        }
    }

    fn read_u32(&mut self) -> Result<u32, CodecError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, CodecError> {
        let s = self.take(8)?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn checked_count(&self, count: u32, min_elem_bytes: usize) -> Result<usize, CodecError> {
        let n = usize::try_from(count).map_err(|_| CodecError::Truncated)?;
        let need = n.checked_mul(min_elem_bytes).ok_or(CodecError::Truncated)?;
        if need > self.remaining() {
            return Err(CodecError::Truncated);
        }
        Ok(n)
    }

    fn read_str(&mut self) -> Result<String, CodecError> {
        let len = self.read_u32()?;
        let n = self.checked_count(len, 1)?;
        let raw = self.take(n)?;
        let s = std::str::from_utf8(raw).map_err(|_| CodecError::InvalidUtf8)?;
        Ok(s.to_string())
    }
}

struct DecodeCtx {
    limits: DecodeLimits,
    total_states: usize,
    total_arcs: usize,
}

impl DecodeCtx {
    fn new(limits: DecodeLimits) -> Self {
        Self {
            limits,
            total_states: 0,
            total_arcs: 0,
        }
    }

    fn reserve_states(&mut self, count: usize) -> Result<(), CodecError> {
        let next = self
            .total_states
            .checked_add(count)
            .ok_or(CodecError::LimitExceeded {
                kind: "states",
                value: usize::MAX,
                limit: self.limits.max_states,
            })?;
        if next > self.limits.max_states {
            return Err(CodecError::LimitExceeded {
                kind: "states",
                value: next,
                limit: self.limits.max_states,
            });
        }
        self.total_states = next;
        Ok(())
    }

    fn reserve_arcs(&mut self, count: usize) -> Result<(), CodecError> {
        let next = self
            .total_arcs
            .checked_add(count)
            .ok_or(CodecError::LimitExceeded {
                kind: "arcs",
                value: usize::MAX,
                limit: self.limits.max_arcs,
            })?;
        if next > self.limits.max_arcs {
            return Err(CodecError::LimitExceeded {
                kind: "arcs",
                value: next,
                limit: self.limits.max_arcs,
            });
        }
        self.total_arcs = next;
        Ok(())
    }
}

fn check_limit(kind: &'static str, value: usize, limit: usize) -> Result<(), CodecError> {
    if value > limit {
        return Err(CodecError::LimitExceeded { kind, value, limit });
    }
    Ok(())
}

pub(crate) fn decode_cascade_bytes(
    bytes: &[u8],
    limits: DecodeLimits,
) -> Result<CascadeLayers, CodecError> {
    check_limit("bytes", bytes.len(), limits.max_bytes)?;
    let mut r = Reader::new(bytes);
    let magic = r.take(MAGIC.len())?;
    if magic != MAGIC {
        return Err(CodecError::BadMagic);
    }
    let version = r.read_u32()?;
    if version != CASCADE_CODEC_VERSION {
        return Err(CodecError::UnsupportedVersion(version));
    }
    let supplied_roots = r.read_bool()?;

    let char_count = r.read_u32()?;
    let char_n = r.checked_count(char_count, 8)?;
    let mut char_ids = BTreeMap::new();
    let mut prev_ch: Option<char> = None;
    for _ in 0..char_n {
        let cp = r.read_u32()?;
        let ch = char::from_u32(cp).ok_or(CodecError::InvalidChar(cp))?;
        if let Some(prev) = prev_ch {
            if ch <= prev {
                return Err(CodecError::UnsortedKeys);
            }
        }
        prev_ch = Some(ch);
        let tok = r.read_u32()?;
        char_ids.insert(ch, tok);
    }

    let names_count = r.read_u32()?;
    let names_len = usize::try_from(names_count).map_err(|_| CodecError::Truncated)?;
    check_limit("layers", names_len, limits.max_layers)?;
    let names_n = r.checked_count(names_count, 4)?;
    let mut names = Vec::with_capacity(names_n);
    for _ in 0..names_n {
        names.push(r.read_str()?);
    }

    let layers_count = r.read_u32()?;
    let layers_len = usize::try_from(layers_count).map_err(|_| CodecError::Truncated)?;
    check_limit("layers", layers_len, limits.max_layers)?;
    let layers_n = r.checked_count(layers_count, MIN_LAYER_BYTES)?;
    let mut ctx = DecodeCtx::new(limits);
    let mut layers = Vec::with_capacity(layers_n);
    for _ in 0..layers_n {
        layers.push(decode_nfa_layer(&mut r, &mut ctx, 0)?);
    }

    let phon_count = r.read_u32()?;
    let phon_n = r.checked_count(phon_count, 12)?;
    let mut phonology = Vec::with_capacity(phon_n);
    for _ in 0..phon_n {
        let layer_raw = r.read_u64()?;
        let layer = usize::try_from(layer_raw).map_err(|_| CodecError::InvalidIndex {
            kind: "phonology_layer",
            index: u32::MAX,
            len: layers.len(),
        })?;
        if layer >= layers.len() {
            let index = u32::try_from(layer).unwrap_or(u32::MAX);
            return Err(CodecError::InvalidIndex {
                kind: "phonology_layer",
                index,
                len: layers.len(),
            });
        }
        let rule = PRuleId(r.read_u32()?);
        phonology.push(PhonologyLayer { layer, rule });
    }

    if r.remaining() != 0 {
        return Err(CodecError::TrailingBytes);
    }

    Ok(CascadeLayers {
        layers,
        names,
        phonology,
        char_ids,
        supplied_roots,
    })
}

fn decode_nfa_layer(
    r: &mut Reader<'_>,
    ctx: &mut DecodeCtx,
    depth: usize,
) -> Result<NfaLayer, CodecError> {
    check_limit("sites_depth", depth, MAX_SITES_DEPTH)?;

    let universe = r.read_u32()?;
    let start = r.read_u32()?;
    let has_edits = r.read_bool()?;

    let sets_count = r.read_u32()?;
    let sets_n = r.checked_count(sets_count, 4)?;
    let mut sets = Vec::with_capacity(sets_n);
    for _ in 0..sets_n {
        sets.push(decode_token_set(r, universe)?);
    }

    let images_count = r.read_u32()?;
    let images_n = r.checked_count(images_count, 4)?;
    let mut images = Vec::with_capacity(images_n);
    for _ in 0..images_n {
        let img_len = r.read_u32()?;
        if img_len != universe {
            return Err(CodecError::InvalidLayer(
                "image table length differs from universe",
            ));
        }
        let n = r.checked_count(img_len, 4)?;
        let mut img = Vec::with_capacity(n);
        for _ in 0..n {
            let tok = r.read_u32()?;
            if tok >= universe && tok != NO_IMAGE {
                return Err(CodecError::InvalidToken {
                    token: tok,
                    universe,
                });
            }
            img.push(tok);
        }
        images.push(img);
    }

    let arcs_count = r.read_u32()?;
    let arcs_n = r.checked_count(arcs_count, MIN_ARC_BYTES)?;
    ctx.reserve_arcs(arcs_n)?;

    // Read states_count lazily after decoding arcs; validate arc targets once state_count is known.
    let mut arcs = Vec::with_capacity(arcs_n);
    for _ in 0..arcs_n {
        arcs.push(decode_arc(r, universe, sets.len(), images.len())?);
    }

    let states_count = r.read_u32()?;
    let states_n = r.checked_count(states_count, MIN_STATE_BYTES)?;
    if states_n == 0 {
        return Err(CodecError::InvalidState {
            state: start,
            state_count: 0,
        });
    }
    if (start as usize) >= states_n {
        return Err(CodecError::InvalidState {
            state: start,
            state_count: states_n,
        });
    }
    ctx.reserve_states(states_n)?;

    let any_edits = arcs.iter().any(|a| a.edits > 0);
    if has_edits != any_edits {
        return Err(CodecError::InvalidLayer(
            "has_edits flag does not match arcs",
        ));
    }
    for arc in &arcs {
        if (arc.to as usize) >= states_n {
            return Err(CodecError::InvalidState {
                state: arc.to,
                state_count: states_n,
            });
        }
    }

    let mut states = Vec::with_capacity(states_n);
    let mut state_arc_refs: usize = 0;
    for _ in 0..states_n {
        let st = decode_state(r, universe, &arcs)?;
        let st_refs = st.eps.len() + st.toks.len() + st.classes.len();
        state_arc_refs = state_arc_refs
            .checked_add(st_refs)
            .ok_or(CodecError::LimitExceeded {
                kind: "arcs",
                value: usize::MAX,
                limit: ctx.limits.max_arcs,
            })?;
        check_limit("arcs", state_arc_refs, ctx.limits.max_arcs)?;
        states.push(st);
    }

    let sites = match r.read_u8()? {
        0 => None,
        1 => Some(Arc::new(decode_nfa_layer(r, ctx, depth + 1)?)),
        other => {
            return Err(CodecError::InvalidDiscriminant {
                kind: "sites",
                value: other,
            });
        }
    };

    Ok(NfaLayer {
        universe,
        start,
        sets,
        images,
        states,
        arcs,
        has_edits,
        sites,
    })
}

fn decode_token_set(r: &mut Reader<'_>, layer_universe: u32) -> Result<TokenSet, CodecError> {
    let universe = r.read_u32()?;
    if universe > layer_universe {
        return Err(CodecError::InvalidLayer(
            "token set universe exceeds layer universe",
        ));
    }
    let word_count = usize::try_from(universe)
        .map_err(|_| CodecError::Truncated)?
        .div_ceil(64);
    let need = word_count.checked_mul(8).ok_or(CodecError::Truncated)?;
    if need > r.remaining() {
        return Err(CodecError::Truncated);
    }
    let mut words = Vec::with_capacity(word_count);
    for _ in 0..word_count {
        words.push(r.read_u64()?);
    }
    let rem_bits = universe % 64;
    if rem_bits != 0 {
        let mask = (1u64 << rem_bits) - 1;
        if let Some(&last) = words.last() {
            if (last & !mask) != 0 {
                return Err(CodecError::InvalidLayer(
                    "token set has out-of-universe bits",
                ));
            }
        }
    }
    Ok(TokenSet::from_raw_parts(universe, words))
}

fn decode_arc(
    r: &mut Reader<'_>,
    universe: u32,
    set_count: usize,
    image_count: usize,
) -> Result<TableArc, CodecError> {
    let input = match r.read_u8()? {
        0 => Input::Eps,
        1 => {
            let t = r.read_u32()?;
            if t >= universe {
                return Err(CodecError::InvalidToken { token: t, universe });
            }
            Input::Tok(t)
        }
        2 => {
            let c = r.read_u32()?;
            if (c as usize) >= set_count {
                return Err(CodecError::InvalidIndex {
                    kind: "set",
                    index: c,
                    len: set_count,
                });
            }
            Input::Class(c)
        }
        other => {
            return Err(CodecError::InvalidDiscriminant {
                kind: "input",
                value: other,
            });
        }
    };

    let output = match r.read_u8()? {
        0 => Output::Eps,
        1 => {
            let t = r.read_u32()?;
            if t >= universe {
                return Err(CodecError::InvalidToken { token: t, universe });
            }
            Output::Tok(t)
        }
        2 => Output::Same,
        3 => {
            let i = r.read_u32()?;
            if (i as usize) >= image_count {
                return Err(CodecError::InvalidIndex {
                    kind: "image",
                    index: i,
                    len: image_count,
                });
            }
            Output::Image(i)
        }
        other => {
            return Err(CodecError::InvalidDiscriminant {
                kind: "output",
                value: other,
            });
        }
    };

    if input == Input::Eps && matches!(output, Output::Same | Output::Image(_)) {
        return Err(CodecError::InvalidLayer(
            "epsilon input arc cannot copy or map token",
        ));
    }
    if matches!(output, Output::Image(_)) && !matches!(input, Input::Class(_)) {
        return Err(CodecError::InvalidLayer(
            "image output requires class input",
        ));
    }

    let to = r.read_u32()?;
    let tags_count = r.read_u32()?;
    let tags_n = r.checked_count(tags_count, 4)?;
    let mut tags = Vec::with_capacity(tags_n);
    for _ in 0..tags_n {
        let raw = r.read_u32()?;
        let tag = Tag(raw);
        if tag.kind().is_err() {
            return Err(CodecError::InvalidTag(raw));
        }
        tags.push(tag);
    }
    let weight = r.read_u32()?;
    let edits = r.read_u8()?;

    Ok(TableArc {
        input,
        output,
        to,
        tags: tags.into_boxed_slice(),
        weight,
        edits,
    })
}

fn decode_state(
    r: &mut Reader<'_>,
    universe: u32,
    arcs: &[TableArc],
) -> Result<NState, CodecError> {
    let is_final = r.read_bool()?;

    let eps_count = r.read_u32()?;
    let eps_n = r.checked_count(eps_count, 4)?;
    let mut eps = Vec::with_capacity(eps_n);
    for _ in 0..eps_n {
        let ai = r.read_u32()?;
        let arc = arcs.get(ai as usize).ok_or(CodecError::InvalidIndex {
            kind: "arc",
            index: ai,
            len: arcs.len(),
        })?;
        if arc.input != Input::Eps {
            return Err(CodecError::InvalidLayer(
                "state eps list references non-epsilon arc",
            ));
        }
        eps.push(ai);
    }

    let toks_count = r.read_u32()?;
    let toks_n = r.checked_count(toks_count, 8)?;
    let mut toks = Vec::with_capacity(toks_n);
    let mut prev_tok: Option<Token> = None;
    for _ in 0..toks_n {
        let t = r.read_u32()?;
        if t >= universe {
            return Err(CodecError::InvalidToken { token: t, universe });
        }
        if let Some(prev) = prev_tok {
            if t < prev {
                return Err(CodecError::UnsortedKeys);
            }
        }
        prev_tok = Some(t);
        let ai = r.read_u32()?;
        let arc = arcs.get(ai as usize).ok_or(CodecError::InvalidIndex {
            kind: "arc",
            index: ai,
            len: arcs.len(),
        })?;
        if arc.input != Input::Tok(t) {
            return Err(CodecError::InvalidLayer(
                "state toks entry disagrees with arc input",
            ));
        }
        toks.push((t, ai));
    }

    let classes_count = r.read_u32()?;
    let classes_n = r.checked_count(classes_count, 4)?;
    let mut classes = Vec::with_capacity(classes_n);
    for _ in 0..classes_n {
        let ai = r.read_u32()?;
        let arc = arcs.get(ai as usize).ok_or(CodecError::InvalidIndex {
            kind: "arc",
            index: ai,
            len: arcs.len(),
        })?;
        if !matches!(arc.input, Input::Class(_)) {
            return Err(CodecError::InvalidLayer(
                "state classes list references non-class arc",
            ));
        }
        classes.push(ai);
    }

    Ok(NState {
        is_final,
        eps,
        toks,
        classes,
    })
}
