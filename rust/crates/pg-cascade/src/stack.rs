//! The compiled layers of one grammar, top (lexicon) to bottom (`Repr`), as the build half hands them over.

use std::collections::BTreeMap;

use pg_grammar::model::PRuleId;

use crate::budget::{BuildMeter, BuildStop};
use crate::codec::{decode_cascade_bytes, encode_cascade_into, CodecError, DecodeLimits};
use crate::layer::{Layer, NfaLayer, ReduceCaps, ScreenLayers, Token};
use crate::screen::{Screen, ScreenCaps, SurfaceBuildCaps};
use crate::{Interrupt, InterruptReason};

/// Magic of the layers-plus-screen envelope; bare layers start with their own magic.
const SCREEN_ENVELOPE_MAGIC: [u8; 4] = *b"PGSB";
const SCREEN_ENVELOPE_VERSION: u32 = 1;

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

    /// The yes/no screen of these layers: reduced, read into tables, and pruned by co-reachability.
    /// A `meter` refusal of the pruning table keeps the screen unpruned; an interrupt stops the build.
    pub fn reduced_screen(
        &self,
        reduce: ReduceCaps,
        caps: ScreenCaps,
        meter: &mut BuildMeter,
        interrupt: &Interrupt,
    ) -> Result<Screen, InterruptReason> {
        let reduced = self.screen_layers_until(reduce, interrupt)?;
        let mut screen = Screen::new(&reduced.refs(), caps);
        if screen.refusal().is_none() {
            if let Err(refused) = screen.add_coreach(meter) {
                match refused.dim {
                    BuildStop::Cancelled => return Err(InterruptReason::Cancelled),
                    BuildStop::Deadline => return Err(InterruptReason::Deadline),
                    _ => {}
                }
            }
            let surface_caps = SurfaceBuildCaps {
                max_bytes: SurfaceBuildCaps::default().max_bytes.min(caps.max_bytes),
                ..SurfaceBuildCaps::default()
            };
            let _ = screen.add_surface_nfa(surface_caps, interrupt)?;
        }
        Ok(screen)
    }

    /// These layers followed by `screen`'s finished tables, so a load need not rebuild them.
    /// A screen with no encoding (a refused one) leaves the bare layers of [`Self::encode_bytes`].
    pub fn encode_with_screen(&self, screen: &Screen) -> Vec<u8> {
        let layers = self.encode_bytes();
        let Some(tables) = screen.encode_tables() else {
            return layers;
        };
        let mut out = Vec::with_capacity(16 + layers.len() + tables.len());
        out.extend_from_slice(&SCREEN_ENVELOPE_MAGIC);
        out.extend_from_slice(&SCREEN_ENVELOPE_VERSION.to_le_bytes());
        out.extend_from_slice(&(layers.len() as u64).to_le_bytes());
        out.extend_from_slice(&layers);
        out.extend_from_slice(&tables);
        out
    }

    /// Reads [`Self::encode_with_screen`] or bare layers.
    /// The screen is `None`, to be rebuilt, for bare layers and for tables of another screen codec version or over `limits`.
    pub fn decode_with_screen(
        bytes: &[u8],
        limits: DecodeLimits,
        caps: ScreenCaps,
    ) -> Result<(Self, Option<Screen>), CodecError> {
        let Some(rest) = bytes.strip_prefix(&SCREEN_ENVELOPE_MAGIC) else {
            return Ok((Self::decode_bytes(bytes, limits)?, None));
        };
        let (version, rest) = rest.split_first_chunk().ok_or(CodecError::Truncated)?;
        let version = u32::from_le_bytes(*version);
        if version != SCREEN_ENVELOPE_VERSION {
            return Err(CodecError::UnsupportedVersion(version));
        }
        let (len, rest) = rest.split_first_chunk().ok_or(CodecError::Truncated)?;
        let len = usize::try_from(u64::from_le_bytes(*len)).map_err(|_| CodecError::Truncated)?;
        let (layers, tables) = rest.split_at_checked(len).ok_or(CodecError::Truncated)?;
        let layers = Self::decode_bytes(layers, limits)?;
        match Screen::decode_tables(tables, limits, caps) {
            Ok(screen) => Ok((layers, Some(screen))),
            Err(CodecError::UnsupportedVersion(_) | CodecError::LimitExceeded { .. }) => {
                Ok((layers, None))
            }
            Err(error) => Err(error),
        }
    }
}
