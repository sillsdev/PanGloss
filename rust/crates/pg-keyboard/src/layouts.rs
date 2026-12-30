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
    #[serde(default)]
    scripts: BTreeMap<String, LanguageEntry>,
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

/// A BCP 47 tag in the case `layouts.json` writes it: language lowercase, script title case, region upper case.
fn canonical_tag(tag: &str) -> Option<String> {
    let mut parts = Vec::new();
    for (i, part) in tag.split('-').enumerate() {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        parts.push(match (i, part.len()) {
            (0, _) => part.to_ascii_lowercase(),
            (_, 4) if part.chars().all(|c| c.is_ascii_alphabetic()) => {
                let lower = part.to_ascii_lowercase();
                format!("{}{}", lower[..1].to_ascii_uppercase(), &lower[1..])
            }
            (_, 2) => part.to_ascii_uppercase(),
            _ => part.to_ascii_lowercase(),
        });
    }
    Some(parts.join("-"))
}

/// The layout `layouts.json` names for an ISO 15924 script code in any case (for example `Latn`).
pub fn layout_for_script(script: &str) -> Option<LayoutChoice> {
    if script.len() != 4 || !script.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let lower = script.to_ascii_lowercase();
    let title = format!("{}{}", lower[..1].to_ascii_uppercase(), &lower[1..]);
    let entry = data().config.scripts.get(&title)?;
    Some(LayoutChoice {
        id: entry.layout.clone(),
        uncertain: entry.uncertain,
    })
}

// Reads only the BCP 47 script position (RFC 5646), stopping before region, variant, extension, or private-use subtags.
fn script_subtag<'a>(parts: &[&'a str]) -> Option<&'a str> {
    if parts.first().is_none_or(|lang| lang.len() == 1) {
        return None;
    }
    let mut i = 1;
    let mut extlangs = 0;
    while i < parts.len()
        && extlangs < 3
        && parts[i].len() == 3
        && parts[i].chars().all(|c| c.is_ascii_alphabetic())
    {
        i += 1;
        extlangs += 1;
    }
    parts
        .get(i)
        .copied()
        .filter(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_alphabetic()))
}

/// The layout `layouts.json` names for a BCP 47 tag in any case, longest prefix first then script subtag fallback; `None` for a malformed or unmapped tag.
pub fn layout_for_language(tag: &str) -> Option<LayoutChoice> {
    let canonical = canonical_tag(tag)?;
    let parts: Vec<&str> = canonical.split('-').collect();
    for n in (1..=parts.len()).rev() {
        if let Some(e) = data().config.languages.get(&parts[..n].join("-")) {
            return Some(LayoutChoice {
                id: e.layout.clone(),
                uncertain: e.uncertain,
            });
        }
    }
    script_subtag(&parts).and_then(layout_for_script)
}

/// Every embedded layout as (id, CLDR name), sorted by id.
pub fn layout_list() -> Vec<(&'static str, &'static str)> {
    data()
        .layouts
        .iter()
        .map(|(id, raw)| (id.as_str(), raw.name.as_str()))
        .collect()
}
