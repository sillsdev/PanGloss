//! Versioned, bounded binary codec for the finished [`Screen`](super::Screen) tables and co-reachability bitset (`b"PGSR"`).

use std::sync::Arc;

use super::coreach::{CoReach, DedupedCoReach};
use super::table::{Table, EPS};
use super::{
    Scratch, Screen, ScreenCaps, ScreenStats, TopMode, WITNESS_MAX_STEPS, WITNESS_MIN_STATES,
};
use crate::codec::{CodecError, DecodeLimits};
use crate::layer::reduce::SET;
use crate::layer::{LabelTable, SetArc, SetOut};

/// Binary format version for `Screen::encode_tables` and `Screen::decode_tables` (v4: optional trailing Tier-1 `SurfaceNfa`).
pub const SCREEN_CODEC_VERSION: u32 = 4;

const MAGIC: [u8; 4] = *b"PGSR";

struct Writer<'a> {
    out: &'a mut Vec<u8>,
}

impl<'a> Writer<'a> {
    fn u8(&mut self, v: u8) {
        self.out.push(v);
    }

    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn count(&mut self, len: usize) {
        self.u32(u32::try_from(len).expect("screen table length exceeds u32::MAX"));
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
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

    fn u8(&mut self) -> Result<u8, CodecError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, CodecError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn u64(&mut self) -> Result<u64, CodecError> {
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
}

fn check_limit(kind: &'static str, value: usize, limit: usize) -> Result<(), CodecError> {
    if value > limit {
        return Err(CodecError::LimitExceeded { kind, value, limit });
    }
    Ok(())
}

fn check_table_bytes(value: u64, limit: u64) -> Result<(), CodecError> {
    if value > limit {
        return Err(CodecError::LimitExceeded {
            kind: "bytes",
            value: usize::try_from(value).unwrap_or(usize::MAX),
            limit: usize::try_from(limit).unwrap_or(usize::MAX),
        });
    }
    Ok(())
}

fn valid_label(lbl: u32, universe: u32, set_count: usize) -> bool {
    if lbl & SET == 0 {
        lbl < universe
    } else {
        ((lbl & !SET) as usize) < set_count
    }
}

fn check_label(
    lbl: u32,
    allow_eps: bool,
    universe: u32,
    set_count: usize,
) -> Result<(), CodecError> {
    if allow_eps && lbl == EPS {
        return Ok(());
    }
    if !valid_label(lbl, universe, set_count) {
        return Err(CodecError::InvalidToken {
            token: lbl,
            universe,
        });
    }
    Ok(())
}

fn check_state(state: u32, state_count: usize) -> Result<(), CodecError> {
    if (state as usize) >= state_count {
        return Err(CodecError::InvalidState { state, state_count });
    }
    Ok(())
}

pub(super) fn encode_screen_into(screen: &Screen, out: &mut Vec<u8>) -> bool {
    if screen.refusal.is_some()
        || !screen.marks.is_empty()
        || !screen.source.is_empty()
        || !screen.top_mode.is_base()
        || screen.extra_top.is_some()
        || screen.guess_top.is_some()
        || screen.extra_mark.is_some()
    {
        return false;
    }
    let mut w = Writer { out };
    w.out.extend_from_slice(&MAGIC);
    w.u32(SCREEN_CODEC_VERSION);
    w.u32(u32::try_from(screen.universe).expect("screen universe exceeds u32::MAX"));
    w.count(screen.tables.len());
    for table in screen.tables.iter() {
        encode_table(table, &mut w);
    }
    w.count(screen.ids.len());
    for &id in screen.ids.iter() {
        w.count(id);
    }
    match screen.coreach.as_ref() {
        None => w.u8(0),
        Some(coreach) => {
            w.u8(1);
            let d = coreach.dedup(screen.tables[screen.ids[0]].finals.len());
            w.count(d.col_ids.len());
            w.count(d.rows);
            w.count(d.cols);
            for &id in d.row_ids.iter().chain(&d.col_ids) {
                w.u32(id);
            }
            for &word in &d.bits {
                w.u64(word);
            }
        }
    }
    match (*screen.surface).as_ref() {
        None => w.u8(0),
        Some(nfa) => {
            w.u8(1);
            nfa.encode_into(w.out);
        }
    }
    true
}

fn encode_table(t: &Table, w: &mut Writer<'_>) {
    w.u32(t.start);
    w.count(t.finals.len());
    let mut byte = 0u8;
    for (i, &is_final) in t.finals.iter().enumerate() {
        if is_final {
            byte |= 1 << (i & 7);
        }
        if (i & 7) == 7 {
            w.u8(byte);
            byte = 0;
        }
    }
    if (t.finals.len() & 7) != 0 {
        w.u8(byte);
    }
    let (stride, set_count, words) = t.labels.raw_parts();
    w.count(stride);
    w.count(set_count);
    for &word in words {
        w.u64(word);
    }
    for q in 0..t.finals.len() {
        w.count(t.quiet[q].len());
        for &(inp, to) in &t.quiet[q] {
            w.u32(inp);
            w.u32(to);
        }
        w.count(t.narrow[q].len());
        for &(out, inp, to) in &t.narrow[q] {
            w.u32(out);
            w.u32(inp);
            w.u32(to);
        }
        w.count(t.wide[q].len());
        for a in &t.wide[q] {
            w.u32(a.input);
            match a.out {
                SetOut::Eps => w.u8(0),
                SetOut::Same => w.u8(1),
                SetOut::Any(lbl) => {
                    w.u8(2);
                    w.u32(lbl);
                }
            }
            w.u32(a.to);
        }
    }
}

pub(super) fn decode_screen_bytes(
    bytes: &[u8],
    limits: DecodeLimits,
    caps: ScreenCaps,
) -> Result<Screen, CodecError> {
    check_limit("bytes", bytes.len(), limits.max_bytes)?;
    let mut r = Reader { bytes, pos: 0 };
    if r.take(MAGIC.len())? != MAGIC {
        return Err(CodecError::BadMagic);
    }
    let version = r.u32()?;
    if version != SCREEN_CODEC_VERSION {
        return Err(CodecError::UnsupportedVersion(version));
    }
    let universe = r.u32()?;
    let table_count = r.u32()?;
    let tables_n = usize::try_from(table_count).map_err(|_| CodecError::Truncated)?;
    check_limit("layers", tables_n, limits.max_layers)?;
    let tables_n = r.checked_count(table_count, 17)?;

    let mut tables = Vec::with_capacity(tables_n);
    let mut total_states = 0usize;
    let mut total_arcs = 0usize;
    let mut total_bytes = 0u64;
    for _ in 0..tables_n {
        let remaining_bytes = caps.max_bytes.saturating_sub(total_bytes);
        let t = decode_table(
            &mut r,
            universe,
            limits,
            remaining_bytes,
            &mut total_states,
            &mut total_arcs,
        )?;
        total_bytes = total_bytes.saturating_add(t.bytes());
        check_table_bytes(total_bytes, caps.max_bytes)?;
        tables.push(Arc::new(t));
    }

    let ids_count = r.u32()?;
    let ids_len = usize::try_from(ids_count).map_err(|_| CodecError::Truncated)?;
    if ids_len == 0 {
        return Err(CodecError::InvalidLayer("screen ids cannot be empty"));
    }
    check_limit("layers", ids_len, limits.max_layers)?;
    let ids_n = r.checked_count(ids_count, 4)?;
    let mut ids = Vec::with_capacity(ids_n);
    for _ in 0..ids_n {
        let id = r.u32()?;
        if (id as usize) >= tables.len() {
            return Err(CodecError::InvalidIndex {
                kind: "table",
                index: id,
                len: tables.len(),
            });
        }
        ids.push(id as usize);
    }

    let mut me = Screen {
        tables: Arc::new(tables),
        ids: Arc::new(ids),
        plan: Arc::new(Vec::new()),
        scratch: Scratch::default(),
        marks: Arc::new(Vec::new()),
        source: Arc::new(Vec::new()),
        universe: universe as usize,
        refusal: None,
        caps,
        ceiling: caps.max_bytes,
        stats: ScreenStats {
            table_bytes: total_bytes,
            ..ScreenStats::default()
        },
        ok_above: Arc::new(Vec::new()),
        coreach: Arc::new(None),
        surface: Arc::new(None),
        top_mode: TopMode::Base,
        overlay_surface: None,
        guess_top: None,
        extra_top: None,
        extra_mark: None,
        found: false,
        cur_ok: false,
        witness_steps: 0,
        witness_min: WITNESS_MIN_STATES,
        witness_max: WITNESS_MAX_STEPS,
        #[cfg(test)]
        witness_hits: 0,
        #[cfg(test)]
        mutation: None,
    };
    me.plan = Arc::new(me.block_plan());

    let coreach = match r.u8()? {
        0 => None,
        1 => {
            if !me.fuses_last() || me.ids.len() < 2 {
                return Err(CodecError::InvalidLayer(
                    "co-reachability table present on non-fused screen",
                ));
            }
            let Some(&last) = me.plan.last().and_then(|b| b.unit.last()) else {
                return Err(CodecError::InvalidLayer(
                    "co-reachability table has no last layer",
                ));
            };
            let n0 = me.tables[me.ids[0]].finals.len();
            let expected_n1 = me.tables[last].finals.len();
            let n1 = r.u32()? as usize;
            if n1 != expected_n1 {
                return Err(CodecError::InvalidLayer(
                    "co-reachability width does not match last table",
                ));
            }
            Some(CoReach::expand(&decode_coreach(&mut r, n0, n1, limits)?))
        }
        other => {
            return Err(CodecError::InvalidDiscriminant {
                kind: "coreach",
                value: other,
            });
        }
    };

    let surface = match r.u8()? {
        0 => None,
        1 => {
            let (nfa, used) = super::surface_acceptor::SurfaceNfa::decode_from(
                &bytes[r.pos..],
                me.universe,
                limits,
                super::surface_acceptor::SURFACE_NFA_MAX_BYTES,
            )?;
            r.pos += used;
            Some(nfa)
        }
        other => {
            return Err(CodecError::InvalidDiscriminant {
                kind: "surface",
                value: other,
            });
        }
    };

    if r.remaining() != 0 {
        return Err(CodecError::TrailingBytes);
    }
    me.coreach = Arc::new(coreach);
    me.surface = Arc::new(surface);
    me.ok_above = Arc::new(me.identity_above());
    Ok(me)
}

fn decode_coreach(
    r: &mut Reader<'_>,
    n0: usize,
    n1: usize,
    limits: DecodeLimits,
) -> Result<DedupedCoReach, CodecError> {
    let too_big = CodecError::LimitExceeded {
        kind: "bytes",
        value: usize::MAX,
        limit: limits.max_bytes,
    };
    let Some(full_bits) = n0.checked_mul(n1) else {
        return Err(too_big);
    };
    check_limit("bytes", full_bits.div_ceil(64) * 8, limits.max_bytes)?;
    let rows = r.u32()? as usize;
    let cols = r.u32()? as usize;
    if rows == 0 || rows > n0 || cols == 0 || cols > n1 {
        return Err(CodecError::InvalidLayer(
            "co-reachability row or column count out of range",
        ));
    }
    let mut ids = |count: usize, len: usize| -> Result<Vec<u32>, CodecError> {
        let raw = r.take(count.checked_mul(4).ok_or(CodecError::Truncated)?)?;
        raw.as_chunks::<4>()
            .0
            .iter()
            .map(|&c| {
                let id = u32::from_le_bytes(c);
                if (id as usize) < len {
                    Ok(id)
                } else {
                    Err(CodecError::InvalidIndex {
                        kind: "co-reachability row or column",
                        index: id,
                        len,
                    })
                }
            })
            .collect()
    };
    let row_ids = ids(n0, rows)?;
    let col_ids = ids(n1, cols)?;
    let Some(total_bits) = rows.checked_mul(cols) else {
        return Err(too_big);
    };
    let raw = r.take(total_bits.div_ceil(64) * 8)?;
    let bits: Vec<u64> = raw
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&c| u64::from_le_bytes(c))
        .collect();
    let used = total_bits & 63;
    if used != 0 && bits.last().is_some_and(|tail| tail >> used != 0) {
        return Err(CodecError::InvalidLayer(
            "co-reachability bitset has nonzero padding bits",
        ));
    }
    Ok(DedupedCoReach {
        row_ids,
        col_ids,
        rows,
        cols,
        bits,
    })
}

fn decode_table(
    r: &mut Reader<'_>,
    universe: u32,
    limits: DecodeLimits,
    max_table_bytes: u64,
    total_states: &mut usize,
    total_arcs: &mut usize,
) -> Result<Table, CodecError> {
    let start = r.u32()?;
    let state_count = r.u32()?;
    let state_n = usize::try_from(state_count).map_err(|_| CodecError::Truncated)?;
    if state_n == 0 {
        return Err(CodecError::InvalidState {
            state: start,
            state_count: 0,
        });
    }
    check_state(start, state_n)?;
    *total_states = total_states
        .checked_add(state_n)
        .ok_or(CodecError::LimitExceeded {
            kind: "states",
            value: usize::MAX,
            limit: limits.max_states,
        })?;
    check_limit("states", *total_states, limits.max_states)?;

    let state_base = (state_n as u64)
        .checked_mul(49)
        .ok_or(CodecError::LimitExceeded {
            kind: "bytes",
            value: usize::MAX,
            limit: usize::try_from(max_table_bytes).unwrap_or(usize::MAX),
        })?;
    check_table_bytes(state_base, max_table_bytes)?;
    let state_alloc = state_n.checked_mul(73).ok_or(CodecError::LimitExceeded {
        kind: "bytes",
        value: usize::MAX,
        limit: limits.max_bytes,
    })?;
    check_limit("bytes", state_alloc, limits.max_bytes)?;

    let final_bytes = state_n.div_ceil(8);
    let raw_finals = r.take(final_bytes)?;
    let rem_final_bits = state_n & 7;
    if rem_final_bits != 0 {
        let mask = (1u8 << rem_final_bits) - 1;
        if let Some(&last) = raw_finals.last() {
            if (last & !mask) != 0 {
                return Err(CodecError::InvalidLayer(
                    "finals bitset has nonzero padding bits",
                ));
            }
        }
    }
    let mut finals = Vec::with_capacity(state_n);
    for i in 0..state_n {
        finals.push((raw_finals[i >> 3] >> (i & 7)) & 1 == 1);
    }

    let expected_stride = (universe as usize).div_ceil(64);
    let stride = r.u32()? as usize;
    if stride != expected_stride {
        return Err(CodecError::InvalidLayer(
            "label table stride does not match universe",
        ));
    }
    let set_count = r.u32()?;
    let set_n = usize::try_from(set_count).map_err(|_| CodecError::Truncated)?;
    if set_n >= SET as usize {
        return Err(CodecError::InvalidLayer(
            "label table set count exceeds SET index space",
        ));
    }
    if stride == 0 && set_n > 0 {
        return Err(CodecError::InvalidLayer(
            "label table cannot contain sets when universe is 0",
        ));
    }
    let word_count = set_n.checked_mul(stride).ok_or(CodecError::Truncated)?;
    let word_bytes = word_count.checked_mul(8).ok_or(CodecError::Truncated)?;
    let index_bytes = set_n.checked_mul(20).ok_or(CodecError::LimitExceeded {
        kind: "bytes",
        value: usize::MAX,
        limit: limits.max_bytes,
    })?;
    let label_bytes = word_bytes
        .checked_add(index_bytes)
        .ok_or(CodecError::LimitExceeded {
            kind: "bytes",
            value: usize::MAX,
            limit: limits.max_bytes,
        })?;
    check_limit("bytes", label_bytes, limits.max_bytes)?;
    check_table_bytes(
        state_base.saturating_add(label_bytes as u64),
        max_table_bytes,
    )?;
    if word_bytes > r.remaining() {
        return Err(CodecError::Truncated);
    }
    let mut words = Vec::with_capacity(word_count);
    for _ in 0..word_count {
        words.push(r.u64()?);
    }
    let rem_tok_bits = universe & 63;
    if rem_tok_bits != 0 && stride > 0 {
        let mask = (1u64 << rem_tok_bits) - 1;
        for i in 0..set_n {
            if (words[(i + 1) * stride - 1] & !mask) != 0 {
                return Err(CodecError::InvalidLayer(
                    "label set has out-of-universe bits",
                ));
            }
        }
    }
    let labels =
        LabelTable::from_raw_parts(stride, set_n, words).map_err(CodecError::InvalidLayer)?;

    let mut kept = state_base.saturating_add(labels.bytes());
    check_table_bytes(kept, max_table_bytes)?;
    let mut quiet = Vec::with_capacity(state_n);
    let mut narrow = Vec::with_capacity(state_n);
    let mut wide = Vec::with_capacity(state_n);

    for _ in 0..state_n {
        let q_len = r.u32()?;
        let q_n = r.checked_count(q_len, 8)?;
        reserve_arcs(total_arcs, q_n, limits.max_arcs)?;
        let mut q_arcs = Vec::with_capacity(q_n);
        let mut prev_q: Option<(u32, u32)> = None;
        for _ in 0..q_n {
            let inp = r.u32()?;
            check_label(inp, true, universe, set_n)?;
            let to = r.u32()?;
            check_state(to, state_n)?;
            if let Some(prev) = prev_q {
                if (inp, to) < prev {
                    return Err(CodecError::UnsortedKeys);
                }
            }
            prev_q = Some((inp, to));
            q_arcs.push((inp, to));
        }

        let n_len = r.u32()?;
        let n_n = r.checked_count(n_len, 12)?;
        reserve_arcs(total_arcs, n_n, limits.max_arcs)?;
        let mut n_arcs = Vec::with_capacity(n_n);
        let mut prev_n: Option<(u32, u32, u32)> = None;
        for _ in 0..n_n {
            let out = r.u32()?;
            if out >= universe {
                return Err(CodecError::InvalidToken {
                    token: out,
                    universe,
                });
            }
            let inp = r.u32()?;
            check_label(inp, true, universe, set_n)?;
            let to = r.u32()?;
            check_state(to, state_n)?;
            if let Some(prev) = prev_n {
                if (out, inp, to) < prev {
                    return Err(CodecError::UnsortedKeys);
                }
            }
            prev_n = Some((out, inp, to));
            n_arcs.push((out, inp, to));
        }

        let w_len = r.u32()?;
        let w_n = r.checked_count(w_len, 9)?;
        reserve_arcs(total_arcs, w_n, limits.max_arcs)?;
        let mut w_arcs = Vec::with_capacity(w_n);
        for _ in 0..w_n {
            let input = r.u32()?;
            check_label(input, true, universe, set_n)?;
            let out = match r.u8()? {
                0 => SetOut::Eps,
                1 => {
                    if input == EPS {
                        return Err(CodecError::InvalidToken {
                            token: input,
                            universe,
                        });
                    }
                    SetOut::Same
                }
                2 => {
                    let lbl = r.u32()?;
                    check_label(lbl, false, universe, set_n)?;
                    SetOut::Any(lbl)
                }
                other => {
                    return Err(CodecError::InvalidDiscriminant {
                        kind: "set_out",
                        value: other,
                    });
                }
            };
            let to = r.u32()?;
            check_state(to, state_n)?;
            w_arcs.push(SetArc { input, out, to });
        }

        kept = kept.saturating_add(q_n as u64 * 8 + n_n as u64 * 12 + w_n as u64 * 16);
        check_table_bytes(kept, max_table_bytes)?;
        quiet.push(q_arcs);
        narrow.push(n_arcs);
        wide.push(w_arcs);
    }

    Ok(Table {
        start,
        finals,
        labels,
        quiet,
        narrow,
        wide,
    })
}

fn reserve_arcs(total_arcs: &mut usize, add: usize, limit: usize) -> Result<(), CodecError> {
    *total_arcs = total_arcs
        .checked_add(add)
        .ok_or(CodecError::LimitExceeded {
            kind: "arcs",
            value: usize::MAX,
            limit,
        })?;
    check_limit("arcs", *total_arcs, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer::{Layer, NfaLayer, ReduceCaps, ScreenLayers};
    use crate::screen::tests::{built_stack, nfa};
    use crate::screen::Screen;
    use crate::tests::Rng;
    use crate::BuildMeter;

    fn sample_screen(with_coreach: bool) -> (Screen, u32) {
        let mut rng = Rng(0x1557_c0de);
        let (uni, layers): (u32, Vec<NfaLayer>) = built_stack(&mut rng, 2);
        let reduced = ScreenLayers::build(&layers, ReduceCaps::default());
        let refs: Vec<&dyn Layer> = reduced.refs();
        let mut screen = Screen::new(&refs, ScreenCaps::default());
        assert_eq!(screen.refusal(), None);
        if with_coreach {
            let mut meter = BuildMeter::default_limits();
            screen.add_coreach(&mut meter).unwrap();
        }
        (screen, uni)
    }

    #[test]
    fn round_trip_preserves_bytes_and_every_answer() {
        for with_coreach in [false, true] {
            let (mut orig, uni) = sample_screen(with_coreach);
            let encoded = orig.encode_tables().expect("plain screen encodes");
            let mut decoded =
                Screen::decode_tables(&encoded, DecodeLimits::default(), ScreenCaps::default())
                    .expect("encoded screen decodes");
            let reencoded = decoded.encode_tables().expect("decoded screen reencodes");
            assert_eq!(encoded, reencoded);
            assert_eq!(orig.coreach.is_some(), decoded.coreach.is_some());

            for len in 0..=3 {
                let mut word = vec![0u32; len];
                loop {
                    let a = orig.screen(&word);
                    let b = decoded.screen(&word);
                    assert_eq!(a, b, "mismatch for word {word:?} (coreach={with_coreach})");
                    let mut pos = len;
                    while pos > 0 {
                        pos -= 1;
                        word[pos] += 1;
                        if word[pos] < uni {
                            break;
                        }
                        word[pos] = 0;
                        if pos == 0 {
                            pos = usize::MAX;
                            break;
                        }
                    }
                    if len == 0 || pos == usize::MAX {
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn decoder_rejects_bad_headers_truncation_trailing_bytes_and_caps() {
        let (screen, _) = sample_screen(true);
        let valid = screen.encode_tables().unwrap();

        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert_eq!(
            Screen::decode_tables(&bad_magic, DecodeLimits::default(), ScreenCaps::default()).err(),
            Some(CodecError::BadMagic)
        );

        let mut bad_version = valid.clone();
        bad_version[4..8].copy_from_slice(&(SCREEN_CODEC_VERSION + 1).to_le_bytes());
        assert_eq!(
            Screen::decode_tables(&bad_version, DecodeLimits::default(), ScreenCaps::default())
                .err(),
            Some(CodecError::UnsupportedVersion(SCREEN_CODEC_VERSION + 1))
        );

        let mut old_version = valid.clone();
        old_version[4..8].copy_from_slice(&(SCREEN_CODEC_VERSION - 1).to_le_bytes());
        assert_eq!(
            Screen::decode_tables(&old_version, DecodeLimits::default(), ScreenCaps::default())
                .err(),
            Some(CodecError::UnsupportedVersion(SCREEN_CODEC_VERSION - 1))
        );

        assert_eq!(
            Screen::decode_tables(
                &valid[..valid.len() - 1],
                DecodeLimits::default(),
                ScreenCaps::default()
            )
            .err(),
            Some(CodecError::Truncated)
        );

        let mut trailing = valid.clone();
        trailing.push(0);
        assert_eq!(
            Screen::decode_tables(&trailing, DecodeLimits::default(), ScreenCaps::default()).err(),
            Some(CodecError::TrailingBytes)
        );

        assert!(matches!(
            Screen::decode_tables(
                &valid,
                DecodeLimits::bounded(valid.len() - 1),
                ScreenCaps::default()
            ),
            Err(CodecError::LimitExceeded { kind: "bytes", .. })
        ));

        let tiny_caps = ScreenCaps {
            max_bytes: 1,
            ..ScreenCaps::default()
        };
        assert!(matches!(
            Screen::decode_tables(&valid, DecodeLimits::default(), tiny_caps),
            Err(CodecError::LimitExceeded { kind: "bytes", .. })
        ));
    }

    #[test]
    fn decoder_rejects_unsorted_rows_and_out_of_range_set_bits() {
        let layer = nfa(
            2,
            &[true],
            &[(0, Some(1), Some(1), 0), (0, Some(0), Some(0), 0)],
        );
        let screen = Screen::new(&[&layer], ScreenCaps::default());
        let bytes = screen.encode_tables().unwrap();
        let decoded =
            Screen::decode_tables(&bytes, DecodeLimits::default(), ScreenCaps::default()).unwrap();
        assert_eq!(decoded.encode_tables().unwrap(), bytes);

        // Corrupt the first narrow arc's output token to exceed universe (2).
        let mut bad_tok = bytes.clone();
        let offset = 4 + 4 + 4 + 4 + 4 + 4 + 1 + 4 + 4 + 4 + 4;
        bad_tok[offset..offset + 4].copy_from_slice(&99u32.to_le_bytes());
        assert!(matches!(
            Screen::decode_tables(&bad_tok, DecodeLimits::default(), ScreenCaps::default()).err(),
            Some(CodecError::InvalidToken { .. })
        ));

        // Corrupt the second narrow arc's output token so narrow rows are unsorted (1 then 0).
        let mut unsorted = bytes;
        unsorted[offset..offset + 4].copy_from_slice(&1u32.to_le_bytes());
        unsorted[offset + 12..offset + 16].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            Screen::decode_tables(&unsorted, DecodeLimits::default(), ScreenCaps::default()).err(),
            Some(CodecError::UnsortedKeys)
        );
    }

    fn minimal_pgsr_header(
        universe: u32,
        state_count: u32,
        stride: u32,
        set_count: u32,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&SCREEN_CODEC_VERSION.to_le_bytes());
        out.extend_from_slice(&universe.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // table_count
        out.extend_from_slice(&0u32.to_le_bytes()); // start
        out.extend_from_slice(&state_count.to_le_bytes());
        out.resize(out.len() + (state_count as usize).div_ceil(8), 0); // finals
        out.extend_from_slice(&stride.to_le_bytes());
        out.extend_from_slice(&set_count.to_le_bytes());
        out
    }

    #[test]
    fn decoder_rejects_zero_universe_sets_and_set_count_aliasing_eps() {
        for bad_sets in [1u32, u32::MAX] {
            let mut bytes = minimal_pgsr_header(0, 1, 0, bad_sets);
            bytes.extend_from_slice(&[0u8; 12]); // quiet/narrow/wide len=0
            bytes.extend_from_slice(&1u32.to_le_bytes()); // ids len=1
            bytes.extend_from_slice(&0u32.to_le_bytes()); // ids[0]=0
            bytes.push(0); // coreach=None
            assert!(
                matches!(
                    Screen::decode_tables(&bytes, DecodeLimits::default(), ScreenCaps::default())
                        .err(),
                    Some(CodecError::InvalidLayer(_))
                ),
                "universe=0 with set_count={bad_sets} must fail cleanly"
            );
        }

        for bad_sets in [SET, u32::MAX] {
            let mut bytes = minimal_pgsr_header(1, 1, 1, bad_sets);
            bytes.extend_from_slice(&[0u8; 16]); // trailing padding so checked_count isn't the only gate
            assert!(
                matches!(
                    Screen::decode_tables(&bytes, DecodeLimits::default(), ScreenCaps::default())
                        .err(),
                    Some(CodecError::InvalidLayer(_))
                ),
                "set_count={bad_sets} >= SET must fail cleanly"
            );
        }

        assert!(LabelTable::from_raw_parts(0, 1, Vec::new()).is_err());
        assert!(LabelTable::from_raw_parts(1, SET as usize, Vec::new()).is_err());
    }

    #[test]
    fn decoder_rejects_set_out_same_with_eps_input() {
        let mut bytes = minimal_pgsr_header(2, 1, 1, 0);
        let finals_idx = bytes.len() - 9;
        bytes[finals_idx] = 1; // finals[0] = true
        bytes.extend_from_slice(&0u32.to_le_bytes()); // quiet len
        bytes.extend_from_slice(&0u32.to_le_bytes()); // narrow len
        bytes.extend_from_slice(&1u32.to_le_bytes()); // wide len
        bytes.extend_from_slice(&EPS.to_le_bytes()); // input = EPS
        bytes.push(1); // SetOut::Same
        bytes.extend_from_slice(&0u32.to_le_bytes()); // to = 0
        bytes.extend_from_slice(&1u32.to_le_bytes()); // ids len
        bytes.extend_from_slice(&0u32.to_le_bytes()); // ids[0]
        bytes.push(0); // coreach = None
        bytes.push(0); // surface = None

        assert!(matches!(
            Screen::decode_tables(&bytes, DecodeLimits::default(), ScreenCaps::default()).err(),
            Some(CodecError::InvalidToken { token: EPS, .. })
        ));
    }

    #[test]
    fn decoder_rejects_oversized_state_count_before_allocation_and_cumulative_table_cap() {
        let bytes = minimal_pgsr_header(1, 200_000, 1, 0);
        let small_caps = ScreenCaps {
            max_bytes: 1024,
            ..ScreenCaps::default()
        };
        assert!(matches!(
            Screen::decode_tables(&bytes, DecodeLimits::default(), small_caps).err(),
            Some(CodecError::LimitExceeded { kind: "bytes", .. })
        ));
        assert!(matches!(
            Screen::decode_tables(
                &bytes,
                DecodeLimits::bounded(bytes.len() + 64),
                ScreenCaps::default()
            )
            .err(),
            Some(CodecError::LimitExceeded { kind: "bytes", .. })
        ));

        let (screen, _) = sample_screen(false);
        let encoded = screen.encode_tables().unwrap();
        let single_table_max = screen.tables.iter().map(|t| t.bytes()).max().unwrap();
        let total_table_bytes = screen.stats().table_bytes;
        assert!(
            total_table_bytes > single_table_max,
            "sample screen needs multiple tables"
        );
        let cap_between = ScreenCaps {
            max_bytes: single_table_max,
            ..ScreenCaps::default()
        };
        assert!(matches!(
            Screen::decode_tables(&encoded, DecodeLimits::default(), cap_between).err(),
            Some(CodecError::LimitExceeded { kind: "bytes", .. })
        ));
    }

    fn sample_layers(seed: u64) -> crate::CascadeLayers {
        let (_, layers) = built_stack(&mut Rng(seed), 2);
        crate::CascadeLayers {
            names: (0..layers.len()).map(|i| format!("layer{i}")).collect(),
            layers,
            phonology: Vec::new(),
            char_ids: Default::default(),
            supplied_roots: false,
        }
    }

    fn built(layers: &crate::CascadeLayers) -> Screen {
        let mut meter = BuildMeter::default_limits();
        let (reduce, caps) = (ReduceCaps::default(), ScreenCaps::default());
        layers
            .reduced_screen(reduce, caps, &mut meter, &Default::default())
            .expect("nothing interrupts the build")
    }

    fn read(
        bytes: &[u8],
        caps: ScreenCaps,
    ) -> Result<(crate::CascadeLayers, Option<Screen>), CodecError> {
        crate::CascadeLayers::decode_with_screen(bytes, DecodeLimits::default(), caps)
    }

    #[test]
    fn co_reachability_survives_row_and_column_dedup_bit_for_bit() {
        let mut rng = Rng(0xc0de_dead);
        for (n0, n1) in [(1usize, 1usize), (3, 64), (5, 65), (70, 130), (129, 7)] {
            let patterns: Vec<Vec<bool>> = (0..3)
                .map(|_| (0..n1).map(|_| rng.next().is_multiple_of(3)).collect())
                .collect();
            let mut live = vec![0u64; (n0 * n1).div_ceil(64)];
            for q0 in 0..n0 {
                let row = &patterns[(rng.next() % 3) as usize];
                for (c, &on) in row.iter().enumerate() {
                    let at = q0 * n1 + c;
                    live[at / 64] |= u64::from(on) << (at % 64);
                }
            }
            let original = CoReach::from_raw_parts(n1, live);
            let expanded = CoReach::expand(&original.dedup(n0));
            assert!(original.pairs(n0).eq(expanded.pairs(n0)), "{n0}x{n1}");
        }
    }

    #[test]
    fn layers_with_a_screen_round_trip_and_bare_layers_carry_none() {
        let layers = sample_layers(0x5c4e_e415);
        let screen = built(&layers);
        let bytes = layers.encode_with_screen(&screen);

        let (decoded_layers, decoded) = read(&bytes, ScreenCaps::default()).unwrap();
        assert_eq!(decoded_layers, layers);
        let decoded = decoded.expect("the envelope carries the screen");
        assert_eq!(decoded.encode_tables(), screen.encode_tables());

        let (bare_layers, none) = read(&layers.encode_bytes(), ScreenCaps::default()).unwrap();
        assert_eq!(bare_layers, layers);
        assert!(none.is_none());
    }

    #[test]
    fn another_screen_version_or_a_screen_over_the_caps_is_rebuilt_not_refused() {
        let layers = sample_layers(0x5c4e_e415);
        let screen = built(&layers);
        let bytes = layers.encode_with_screen(&screen);
        let tables_at = 16 + layers.encode_bytes().len();

        let mut other = bytes.clone();
        other[tables_at + 4..tables_at + 8]
            .copy_from_slice(&(SCREEN_CODEC_VERSION + 1).to_le_bytes());
        assert!(read(&other, ScreenCaps::default()).unwrap().1.is_none());

        let tiny = ScreenCaps {
            max_bytes: 1,
            ..ScreenCaps::default()
        };
        assert!(read(&bytes, tiny).unwrap().1.is_none());

        let mut damaged = bytes.clone();
        damaged[tables_at] = b'X';
        assert_eq!(
            read(&damaged, ScreenCaps::default()).err(),
            Some(CodecError::BadMagic)
        );
        assert_eq!(
            read(&bytes[..tables_at - 1], ScreenCaps::default()).err(),
            Some(CodecError::Truncated)
        );
    }
}
