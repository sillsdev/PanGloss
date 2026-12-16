//! The embedded CLDR layouts and the language-to-layout map.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

const GENERATED: &str = include_str!("../data/layouts.generated.json");
const CONFIG: &str = include_str!("../data/layouts.json");

/// The layers a layout is read for; Caps Lock layers are not modelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
pub enum Layer {
    /// No modifier.
    #[serde(rename = "base")]
    Base,
    /// Shift.
    #[serde(rename = "shift")]
    Shift,
    /// AltGr.
    #[serde(rename = "altgr")]
    AltGr,
    /// AltGr and Shift.
    #[serde(rename = "altgr-shift")]
    AltGrShift,
}

#[derive(Deserialize)]
struct Generated {
    cldr: Cldr,
    layouts: BTreeMap<String, RawLayout>,
}

#[derive(Deserialize)]
struct Cldr {
    tag: String,
}

#[derive(Deserialize)]
struct RawLayout {
    name: String,
    layers: BTreeMap<Layer, BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct Config {
    default: String,
    languages: BTreeMap<String, LanguageEntry>,
}

#[derive(Deserialize)]
struct LanguageEntry {
    layout: String,
    #[serde(default)]
    uncertain: bool,
}

/// A keyboard: what each key types, by layer and ISO 9995 position (`E00`..`E13`, `D01`.., `C01`.., `B00`..).
#[derive(Debug, Clone)]
pub struct Layout {
    /// `fr-windows`.
    pub id: String,
    /// `French`.
    pub name: String,
    /// The CLDR release, `42`.
    pub version: String,
    /// `cldr:<layout>`: the `source` of the cost table.
    pub source: String,
    /// The typed text of each key.
    pub layers: BTreeMap<Layer, BTreeMap<String, String>>,
}

/// The layout a language tag maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutChoice {
    /// The layout id.
    pub id: String,
    /// The pick is a guess a person should confirm.
    pub uncertain: bool,
}

struct Data {
    tag: String,
    layouts: BTreeMap<String, RawLayout>,
    config: Config,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let generated: Generated =
            serde_json::from_str(GENERATED).expect("embedded layouts.generated.json parses");
        let config: Config = serde_json::from_str(CONFIG).expect("embedded layouts.json parses");
        Data {
            tag: generated
                .cldr
                .tag
                .trim_start_matches("release-")
                .to_string(),
            layouts: generated.layouts,
            config,
        }
    })
}

/// US QWERTY: what nothing-is-known falls back to.
pub fn default_layout_id() -> &'static str {
    &data().config.default
}

/// Every embedded layout id, sorted.
pub fn layout_ids() -> Vec<&'static str> {
    data().layouts.keys().map(String::as_str).collect()
}

/// The embedded layout with this id.
pub fn layout(id: &str) -> Option<Layout> {
    let d = data();
    let raw = d.layouts.get(id)?;
    Some(Layout {
        id: id.to_string(),
        name: raw.name.clone(),
        version: d.tag.clone(),
        source: format!("cldr:{}", cldr_name(id)),
        layers: raw.layers.clone(),
    })
}

/// `en-windows` is CLDR's `en-t-k0-windows`; `de-CH-osx` is `de-CH-t-k0-osx`; `ar-windows-azerty` is `ar-t-k0-windows-azerty`.
fn cldr_name(id: &str) -> String {
    let at = ["-windows", "-osx"].iter().filter_map(|p| id.find(p)).min();
    match at {
        Some(i) if i > 0 => format!("{}-t-k0{}", &id[..i], &id[i..]),
        _ => id.to_string(),
    }
}

/// The layout `layouts.json` names for a BCP 47 tag: the full tag, then shorter prefixes down to the language.
/// `None` means no layout is named; the caller falls back to [`default_layout_id`].
pub fn layout_for_language(tag: &str) -> Option<LayoutChoice> {
    let parts: Vec<&str> = tag.split('-').collect();
    for n in (1..=parts.len()).rev() {
        if let Some(e) = data().config.languages.get(&parts[..n].join("-")) {
            return Some(LayoutChoice {
                id: e.layout.clone(),
                uncertain: e.uncertain,
            });
        }
    }
    None
}
