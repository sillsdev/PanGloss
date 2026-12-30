//! Keyboard layouts to `pangloss.costTable/1` (#1052).
//!
//! The table says how likely each edit is as a typing slip. A key next to the intended one costs less than a far one, the
//! same physical key on another layer (Shift, AltGr) costs a little more than a neighbour, and every grapheme the layout can
//! type is cheaper to drop or add than one it cannot. The numbers are priors ([`costs`]), to be replaced by typing data.
//!
//! This crate holds no engine code: it reads the CLDR release-42 layouts embedded in the binary (Unicode licence in
//! `UNICODE-LICENSE.txt`) and returns a plain table. `pg-service` validates the table when `suggest` receives it.
//!
//! The layout data is `data/layouts.generated.json`, produced by `tools/gen-keyboard-layouts.js` from the CLDR release-42
//! `keyboards/{windows,osx}` XML named by URL and sha256 in `data/cldr-pins.json`; CI checks it reproduces byte for byte.

pub mod costs;
pub mod grid;
pub mod kmx;
mod layouts;
mod table;

pub use kmx::{decode_base64, read_kmx, KmxError, KmxKeyboard, KmxReport, MAX_KMX_BYTES};
pub use layouts::{
    default_layout_id, layout, layout_for_language, layout_for_script, layout_ids, layout_list,
    Layer, Layout, LayoutChoice,
};
pub use table::{
    build_cost_table, key_grapheme, table_key, ConfusablePair, CostTable, DefaultCosts,
};
