//! Keyboard layouts to `pangloss.costTable/1` (#1052).
//!
//! The table says how likely each edit is as a typing slip. A key next to the intended one costs less than a far one, the
//! same physical key on another layer (Shift, AltGr) costs a little more than a neighbour, and every grapheme the layout can
//! type is cheaper to drop or add than one it cannot. The numbers are priors ([`costs`]), to be replaced by typing data.
//!
//! This crate holds no engine code: it reads the CLDR release-42 layouts embedded in the binary (Unicode licence in
//! `UNICODE-LICENSE.txt`) and returns a plain table. `pg-service` validates the table when `suggest` receives it.
//!
//! The layout data is `data/layouts.generated.json`, produced from the CLDR `keyboards/{windows,osx}` XML by vern's
//! `scripts/gen-keyboard-layouts.mjs` (tag `release-42`, commit `f800890ea86482c2eb5f73224897f4a8bc0b653a`).

pub mod costs;
pub mod grid;
mod layouts;
mod table;

pub use layouts::{
    default_layout_id, layout, layout_for_language, layout_ids, Layer, Layout, LayoutChoice,
};
pub use table::{build_cost_table, key_grapheme, table_key, CostTable, DefaultCosts};
