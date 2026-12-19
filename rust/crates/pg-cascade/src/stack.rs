//! The compiled layers of one grammar, top (lexicon) to bottom (`Repr`), as the build half hands them over.

use std::collections::BTreeMap;

use pg_grammar::model::PRuleId;

use crate::codec::{decode_cascade_bytes, encode_cascade_into, CodecError, DecodeLimits};
use crate::layer::{Layer, NfaLayer, ReduceCaps, ScreenLayers, Token};

/// A layer that is one phonological rule's rewrite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhonologyLayer {
    pub layer: usize,
    pub rule: PRuleId,
}

/// The compiled layers of one grammar, top (lexicon) to bottom (`Repr`), and the character table
/// of the word tape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CascadeLayers {
    pub layers: Vec<NfaLayer>,
    pub names: Vec<String>,
    /// The layer of every rewrite rule the build placed, by the rule it came from.
    pub phonology: Vec<PhonologyLayer>,
    /// NFD character to its token on the word tape (what `Repr` writes).
    pub char_ids: BTreeMap<char, Token>,
    /// Whether the cascade was built for a reference morpher that carries supplied roots.
    pub supplied_roots: bool,
}

impl CascadeLayers {
    /// Serializes this cascade into the versioned binary format.
    pub fn encode_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    /// Appends this cascade in the versioned binary format to `out`.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        encode_cascade_into(self, out);
    }

    /// Decodes a cascade from `bytes` while enforcing `limits` and every structural invariant.
    pub fn decode_bytes(bytes: &[u8], limits: DecodeLimits) -> Result<Self, CodecError> {
        decode_cascade_bytes(bytes, limits)
    }

    pub fn layer_refs(&self) -> Vec<&dyn Layer> {
        self.layers.iter().map(|l| l as &dyn Layer).collect()
    }

    /// The layers reduced and composed for the yes/no screen, once per grammar (#662, #1024): the
    /// screen borrows [`ScreenLayers::refs`].
    pub fn screen_layers(&self, caps: ReduceCaps) -> ScreenLayers<'_> {
        ScreenLayers::build(&self.layers, caps)
    }

    /// [`Self::screen_layers`] that stops with the reason when `interrupt` fires between two layers.
    pub fn screen_layers_until(
        &self,
        caps: ReduceCaps,
        interrupt: &crate::Interrupt,
    ) -> Result<ScreenLayers<'_>, crate::InterruptReason> {
        ScreenLayers::build_until(&self.layers, caps, interrupt)
    }
}
