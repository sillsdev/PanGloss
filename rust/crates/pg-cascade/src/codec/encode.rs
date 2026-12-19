//! Deterministic little-endian binary encoder for `CascadeLayers`.

use super::{CASCADE_CODEC_VERSION, MAGIC};
use crate::layer::{Input, NState, NfaLayer, Output, TableArc, TokenSet};
use crate::stack::CascadeLayers;

struct Writer<'a> {
    out: &'a mut Vec<u8>,
}

impl<'a> Writer<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self { out }
    }

    fn u8(&mut self, v: u8) {
        self.out.push(v);
    }

    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn count(&mut self, len: usize) {
        let v = u32::try_from(len).expect("cascade table length exceeds u32::MAX");
        self.u32(v);
    }

    fn str(&mut self, s: &str) {
        self.count(s.len());
        self.out.extend_from_slice(s.as_bytes());
    }
}

pub(crate) fn encode_cascade_into(cascade: &CascadeLayers, out: &mut Vec<u8>) {
    let mut w = Writer::new(out);
    w.out.extend_from_slice(&MAGIC);
    w.u32(CASCADE_CODEC_VERSION);
    w.bool(cascade.supplied_roots);

    // BTreeMap yields keys in strictly ascending scalar order for deterministic bytes.
    w.count(cascade.char_ids.len());
    for (&ch, &tok) in &cascade.char_ids {
        w.u32(u32::from(ch));
        w.u32(tok);
    }

    w.count(cascade.names.len());
    for name in &cascade.names {
        w.str(name);
    }

    w.count(cascade.layers.len());
    for layer in &cascade.layers {
        encode_nfa_layer(layer, &mut w);
    }

    w.count(cascade.phonology.len());
    for phon in &cascade.phonology {
        let layer_u64 = u64::try_from(phon.layer).expect("layer index exceeds u64");
        w.u64(layer_u64);
        w.u32(phon.rule.0);
    }
}

fn encode_nfa_layer(layer: &NfaLayer, w: &mut Writer<'_>) {
    w.u32(layer.universe);
    w.u32(layer.start);
    w.bool(layer.has_edits);

    w.count(layer.sets.len());
    for set in &layer.sets {
        encode_token_set(set, w);
    }

    w.count(layer.images.len());
    for img in &layer.images {
        w.count(img.len());
        for &tok in img {
            w.u32(tok);
        }
    }

    w.count(layer.arcs.len());
    for arc in &layer.arcs {
        encode_arc(arc, w);
    }

    w.count(layer.states.len());
    for st in &layer.states {
        encode_state(st, w);
    }

    match &layer.sites {
        None => w.u8(0),
        Some(sites) => {
            w.u8(1);
            encode_nfa_layer(sites, w);
        }
    }
}

fn encode_token_set(set: &TokenSet, w: &mut Writer<'_>) {
    w.u32(set.universe());
    for &word in set.words() {
        w.u64(word);
    }
}

fn encode_arc(arc: &TableArc, w: &mut Writer<'_>) {
    match arc.input {
        Input::Eps => w.u8(0),
        Input::Tok(t) => {
            w.u8(1);
            w.u32(t);
        }
        Input::Class(c) => {
            w.u8(2);
            w.u32(c);
        }
    }
    match arc.output {
        Output::Eps => w.u8(0),
        Output::Tok(t) => {
            w.u8(1);
            w.u32(t);
        }
        Output::Same => w.u8(2),
        Output::Image(i) => {
            w.u8(3);
            w.u32(i);
        }
    }
    w.u32(arc.to);
    w.count(arc.tags.len());
    for &tag in &arc.tags {
        w.u32(tag.0);
    }
    w.u32(arc.weight);
    w.u8(arc.edits);
}

fn encode_state(st: &NState, w: &mut Writer<'_>) {
    w.bool(st.is_final);
    w.count(st.eps.len());
    for &ai in &st.eps {
        w.u32(ai);
    }
    w.count(st.toks.len());
    for &(tok, ai) in &st.toks {
        w.u32(tok);
        w.u32(ai);
    }
    w.count(st.classes.len());
    for &ai in &st.classes {
        w.u32(ai);
    }
}
