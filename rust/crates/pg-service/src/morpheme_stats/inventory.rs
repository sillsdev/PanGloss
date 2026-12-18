//! What a grammar offers to count: its morphemes and the groups it defines over them.

use std::collections::{BTreeMap, HashMap};

use pg_grammar::model::{Grammar, SynFeatureKind};
use pg_lexicon::{ClassCatalog, ClassPartKind};
use sha2::{Digest, Sha256};

use super::shape::ShapeLexicon;

pub(super) const POS: &str = "pos";
pub(super) const STEM_CLASS: &str = "stemClass";
pub(super) const INFLECTION_CLASS: &str = "inflectionClass";
pub(super) const EXCEPTION_FEATURE: &str = "exceptionFeature";
pub(super) const AFFIX_SLOT: &str = "affixSlot";

pub(super) struct MorphemeDef {
    pub key: String,
    pub kind: &'static str,
    /// The groups every reading with this morpheme is in: a root's classes, an affix's slots.
    pub groups: Vec<usize>,
}

pub(super) struct GroupDef {
    pub kind: &'static str,
    pub key: String,
}

/// Morphemes by their ordinal in the grammar, groups by index, and the digest of both.
pub(super) struct Inventory {
    pub morphemes: Vec<MorphemeDef>,
    pub groups: Vec<GroupDef>,
    pub digest: String,
    pub shape: ShapeIds,
}

/// The class key of the roots no stem class describes: one shared class, present only when the grammar has such roots.
pub(super) const NO_CLASS_KEY: &str = "";
const NO_CLASS: u32 = u32::MAX;

/// What a morpheme ordinal is to the shape statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// A root, by dense id, with the dense id of its stem class, or of the shared class of roots no class describes.
    Root { id: u32, class: u32 },
    /// An affix, by dense id.
    Affix(u32),
}

/// The dense ids the shape tables use: stem classes by signature, roots and affixes by authored key.
pub(super) struct ShapeIds {
    pub classes: Vec<String>,
    /// Dense class id for each named stem class signature (`NO_CLASS_KEY` excluded).
    pub class_ids: HashMap<String, u32>,
    pub roots: Vec<String>,
    pub affixes: Vec<String>,
    /// By morpheme ordinal.
    pub roles: Vec<Role>,
    pub lexicon: ShapeLexicon,
}

impl ShapeIds {
    /// Maps a supplied root (`<entry_id>:<signature_id>`) to its dense stem class id in `classes`.
    pub(super) fn supplied_class(&self, root: Option<&pg_parse::SuppliedRoot>) -> Option<u32> {
        let (_, signature) = root?.realization_id.rsplit_once(':')?;
        self.class_ids.get(signature).copied()
    }

    fn of(morphemes: &[MorphemeDef], groups: &[GroupDef]) -> Result<Self, String> {
        let mut class_of_group: HashMap<usize, u32> = HashMap::new();
        let mut classes = Vec::new();
        let mut class_ids = HashMap::new();
        for (index, def) in groups.iter().enumerate() {
            if def.kind == STEM_CLASS {
                let class_id = classes.len() as u32;
                class_of_group.insert(index, class_id);
                if !def.key.is_empty() {
                    class_ids.insert(def.key.clone(), class_id);
                }
                classes.push(def.key.clone());
            }
        }
        let mut symbols: HashMap<Vec<usize>, u32> = HashMap::from([(Vec::new(), 0)]);
        let (mut roots, mut affixes): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let (mut root_ids, mut affix_ids): (HashMap<&str, u32>, HashMap<&str, u32>) =
            (HashMap::new(), HashMap::new());
        let (mut root_class, mut affix_slot) = (Vec::new(), Vec::new());
        let mut roles = Vec::with_capacity(morphemes.len());
        for def in morphemes {
            let role = if def.kind == "root" {
                let class = def
                    .groups
                    .iter()
                    .find_map(|g| class_of_group.get(g).copied())
                    .unwrap_or(NO_CLASS);
                let id = *root_ids.entry(&def.key).or_insert_with(|| {
                    roots.push(def.key.clone());
                    root_class.push(class);
                    roots.len() as u32 - 1
                });
                Role::Root { id, class }
            } else {
                let mut slots: Vec<usize> = def
                    .groups
                    .iter()
                    .copied()
                    .filter(|&g| groups[g].kind == AFFIX_SLOT)
                    .collect();
                slots.sort_unstable();
                let next = symbols.len() as u32;
                let symbol = *symbols.entry(slots).or_insert(next);
                let id = *affix_ids.entry(&def.key).or_insert_with(|| {
                    affixes.push(def.key.clone());
                    affix_slot.push(symbol);
                    affixes.len() as u32 - 1
                });
                Role::Affix(id)
            };
            roles.push(role);
        }
        if root_class.contains(&NO_CLASS) {
            let none = classes.len() as u32;
            classes.push(NO_CLASS_KEY.to_string());
            for c in root_class.iter_mut().filter(|c| **c == NO_CLASS) {
                *c = none;
            }
            for role in roles.iter_mut() {
                if let Role::Root { class, .. } = role {
                    if *class == NO_CLASS {
                        *class = none;
                    }
                }
            }
        }
        let mut class_size = vec![0u32; classes.len()];
        for c in &root_class {
            class_size[*c as usize] += 1;
        }
        let lexicon =
            ShapeLexicon::new(class_size, root_class, affix_slot).map_err(|e| e.to_string())?;
        Ok(Self {
            classes,
            class_ids,
            roots,
            affixes,
            roles,
            lexicon,
        })
    }
}

/// Interns groups by kind and key, so a feature met in many classes is one group.
#[derive(Default)]
struct Groups {
    defs: Vec<GroupDef>,
    index: BTreeMap<(&'static str, String), usize>,
}

impl Groups {
    fn get(&mut self, kind: &'static str, key: &str) -> usize {
        if let Some(&at) = self.index.get(&(kind, key.to_string())) {
            return at;
        }
        self.defs.push(GroupDef {
            kind,
            key: key.to_string(),
        });
        self.index
            .insert((kind, key.to_string()), self.defs.len() - 1);
        self.defs.len() - 1
    }
}

impl Inventory {
    pub(super) fn of(grammar: &Grammar) -> Result<Self, String> {
        let mut groups = Groups::default();
        if let Some(feature) = grammar
            .syn_features
            .features
            .get(grammar.syn_features.pos.0 as usize)
        {
            if let SynFeatureKind::Symbolic { symbols, .. } = &feature.kind {
                for (id, _) in symbols {
                    groups.get(POS, id);
                }
            }
        }
        let mut morphemes: Vec<MorphemeDef> = grammar
            .morphemes
            .iter()
            .map(|info| MorphemeDef {
                key: info.xml_key.clone(),
                kind: "affix",
                groups: Vec::new(),
            })
            .collect();
        add_classes(grammar, &mut groups, &mut morphemes)?;
        add_slots(grammar, &mut groups, &mut morphemes);
        let digest = digest_of(&morphemes, &groups.defs);
        let shape = ShapeIds::of(&morphemes, &groups.defs)?;
        Ok(Self {
            morphemes,
            groups: groups.defs,
            digest,
            shape,
        })
    }
}

/// Roots: their stem class, and the inflection classes and exception features it names.
fn add_classes(
    grammar: &Grammar,
    groups: &mut Groups,
    morphemes: &mut [MorphemeDef],
) -> Result<(), String> {
    let catalog = ClassCatalog::from_grammar(grammar)?;
    let infos: BTreeMap<_, _> = catalog.infos_with([]).into_iter().collect();
    for signature in catalog.signatures() {
        let info = &infos[&signature.id];
        groups.get(STEM_CLASS, signature.id.as_str());
        for part in &info.parts {
            let kind = match part.kind {
                ClassPartKind::Pos => continue,
                ClassPartKind::InflectionClass => INFLECTION_CLASS,
                ClassPartKind::RuleFeature => EXCEPTION_FEATURE,
            };
            groups.get(kind, &part.id);
        }
    }
    for entry in &grammar.entries {
        let Some(def) = morphemes.get_mut(entry.morpheme.0 as usize) else {
            continue;
        };
        // The first entry of a morpheme gives it its classes.
        if def.kind == "root" {
            continue;
        }
        def.kind = "root";
        let Some(signature) = catalog.exact_for_pattern_entry(grammar, entry) else {
            continue;
        };
        let info = &infos[&signature.id];
        def.groups
            .push(groups.get(STEM_CLASS, signature.id.as_str()));
        for part in &info.parts {
            let kind = match part.kind {
                ClassPartKind::Pos => continue,
                ClassPartKind::InflectionClass => INFLECTION_CLASS,
                ClassPartKind::RuleFeature => EXCEPTION_FEATURE,
            };
            def.groups.push(groups.get(kind, &part.id));
        }
    }
    Ok(())
}

/// Affixes: the slot of each template a rule of the morpheme sits in.
fn add_slots(grammar: &Grammar, groups: &mut Groups, morphemes: &mut [MorphemeDef]) {
    for (t, template) in grammar.templates.iter().enumerate() {
        let template_key = template
            .source_guid
            .clone()
            .or_else(|| template.name.clone())
            .unwrap_or_else(|| format!("#{t}"));
        for (s, slot) in template.slots.iter().enumerate() {
            let slot_name = slot.name.clone().unwrap_or_else(|| format!("#{s}"));
            let key = slot
                .source_guid
                .clone()
                .unwrap_or_else(|| format!("{template_key}/{slot_name}"));
            let group = groups.get(AFFIX_SLOT, &key);
            for rule in &slot.rules {
                let Some(morpheme) = grammar
                    .mrules
                    .get(rule.0 as usize)
                    .and_then(|r| r.morpheme())
                else {
                    continue;
                };
                if let Some(def) = morphemes.get_mut(morpheme.0 as usize) {
                    if !def.groups.contains(&group) {
                        def.groups.push(group);
                    }
                }
            }
        }
    }
}

/// The digest binds counts to the keys they name: every morpheme and group, with the kind of each, sorted.
fn digest_of(morphemes: &[MorphemeDef], groups: &[GroupDef]) -> String {
    let mut lines: Vec<String> = morphemes
        .iter()
        .map(|m| format!("morpheme\t{}\t{}", m.key, m.kind))
        .chain(
            groups
                .iter()
                .map(|g| format!("group\t{}\t{}", g.kind, g.key)),
        )
        .collect();
    lines.sort();
    lines.dedup();
    let mut hasher = Sha256::new();
    for line in &lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    format!("sha256:{:x}", hasher.finalize())
}
