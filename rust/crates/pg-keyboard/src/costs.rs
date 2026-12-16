//! The one place the keyboard cost priors live. These are guesses to be replaced by typing data later.

/// Substituting a key for an adjacent one on the same layer, at one key width; scaled by distance.
pub const SUB_ADJACENT: f64 = 0.5;
/// Inserting or deleting a grapheme the layout can type (a finger that slipped onto a neighbour).
pub const INDEL_KEYED: f64 = 0.6;
/// The same physical key on another layer (Shift or AltGr forgotten or stuck).
pub const LAYER_SWITCH: f64 = 0.6;
/// Swapping two neighbouring keystrokes; the table leaves it at this default.
pub const TRANS: f64 = 0.8;
/// The farthest centre-to-centre distance, in key widths, still counted as adjacent.
pub const MAX_NEIGHBOUR_DISTANCE: f64 = 1.5;
/// What `suggest` charges for a pair the table does not list.
pub const DEFAULT_SUB: f64 = 1.0;
/// What `suggest` charges for an extra grapheme the table does not list.
pub const DEFAULT_INS: f64 = 1.0;
/// What `suggest` charges for a missing grapheme the table does not list.
pub const DEFAULT_DEL: f64 = 1.0;
/// Bump when the priors or the geometry change, so cached tables rebuild.
pub const COST_MODEL_VERSION: u32 = 1;
