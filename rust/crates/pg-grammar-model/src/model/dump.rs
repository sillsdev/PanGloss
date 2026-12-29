//! The deterministic structural dump of a `Grammar` used by the loader gate.

use std::fmt::Write as _;

use super::*;

impl Grammar {
    /// A normalized, deterministic, human-readable structural inventory of the grammar, for the
    /// plan §8 layer-1 loader gate (diffed against counts derived independently from the XML).
    /// Mirrors the style of `pg_grammar::GrammarPhonology::dump_char_defs`; iterates only `Vec`
    /// order and interner id order (never a `HashMap`), so it is stable across re-loads.
    pub fn dump_grammar(&self) -> String {
        let mut out = String::new();

        // Syntactic feature system.
        let _ = writeln!(
            out,
            "syn_features={} pos={} head={:?}",
            self.syn_features.features.len(),
            self.syn_features.pos.0,
            self.syn_features.head.map(|f| f.0)
        );
        for (i, f) in self.syn_features.features.iter().enumerate() {
            let kind = match &f.kind {
                SynFeatureKind::Symbolic {
                    symbols,
                    default_symbol,
                } => format!(
                    "Symbolic symbols={} default={default_symbol:?}",
                    symbols.len()
                ),
                SynFeatureKind::Complex => "Complex".to_string(),
            };
            let _ = writeln!(out, "  feat[{i}] id={} name={} {kind}", f.xml_id, f.name);
        }

        // MPR features and groups.
        let _ = writeln!(out, "mpr_features={}", self.mpr_names.len());
        for (i, n) in self.mpr_names.iter().enumerate() {
            let _ = writeln!(out, "  mpr[{i}] {n}");
        }
        let _ = writeln!(out, "mpr_groups={}", self.mpr_groups.len());
        for (i, g) in self.mpr_groups.iter().enumerate() {
            let _ = writeln!(
                out,
                "  group[{i}] name={:?} match={:?} output={:?} members={:#b}",
                g.name, g.match_type, g.output, g.members
            );
        }

        // Natural classes.
        let _ = writeln!(out, "natural_classes={}", self.natural_classes.len());
        for (i, nc) in self.natural_classes.iter().enumerate() {
            let kind = match &nc.kind {
                NaturalClassKind::Feature(v) => format!("Feature lanes={}", v.len()),
                NaturalClassKind::Segments(v)
                | NaturalClassKind::SharedFeatures { listed: v, .. } => {
                    format!("Segments segs={}", v.len())
                }
            };
            let _ = writeln!(out, "  nc[{i}] id={} name={:?} {kind}", nc.xml_id, nc.name);
        }

        // Phonological rules.
        let _ = writeln!(out, "prules={}", self.prules.len());
        for (i, p) in self.prules.iter().enumerate() {
            match p {
                PhonRuleDef::Rewrite(p) => {
                    let _ = writeln!(
                        out,
                        "  prule[{i}] id={} mode={:?} dir={:?} lhs_nodes={} subrules={}",
                        p.xml_id,
                        p.mode,
                        p.dir,
                        p.lhs.nodes.len(),
                        p.subrules.len()
                    );
                }
                PhonRuleDef::Metathesis(p) => {
                    let _ = writeln!(
                        out,
                        "  prule[{i}] id={} Metathesis dir={:?} pattern_nodes={} left_switch={} right_switch={}",
                        p.xml_id,
                        p.dir,
                        p.pattern.nodes.len(),
                        p.left_switch,
                        p.right_switch
                    );
                }
            }
        }

        // Morphological rules.
        let _ = writeln!(out, "mrules={}", self.mrules.len());
        for (i, m) in self.mrules.iter().enumerate() {
            match m {
                MorphRuleDef::AffixProcess(a) => {
                    let _ = writeln!(
                        out,
                        "  mrule[{i}] AffixProcess morpheme={} allomorphs={}",
                        a.morpheme.0,
                        a.allomorphs.len()
                    );
                }
                MorphRuleDef::Compounding(c) => {
                    let _ = writeln!(
                        out,
                        "  mrule[{i}] Compounding id={} subrules={}",
                        c.xml_id,
                        c.subrules.len()
                    );
                }
                MorphRuleDef::Realizational(r) => {
                    let _ = writeln!(
                        out,
                        "  mrule[{i}] Realizational morpheme={} allomorphs={}",
                        r.morpheme.0,
                        r.allomorphs.len()
                    );
                }
            }
        }

        // Affix templates.
        let _ = writeln!(out, "templates={}", self.templates.len());
        for (i, t) in self.templates.iter().enumerate() {
            let _ = writeln!(
                out,
                "  template[{i}] name={:?} final={} slots={}",
                t.name,
                t.is_final,
                t.slots.len()
            );
            for (j, s) in t.slots.iter().enumerate() {
                let _ = writeln!(
                    out,
                    "    slot[{j}] name={:?} optional={} rules={}",
                    s.name,
                    s.optional,
                    s.rules.len()
                );
            }
        }

        // Lexicon (totals; per-entry lines would be O(thousands) for Sena).
        let total_root_allos: usize = self.entries.iter().map(|e| e.allomorphs.len()).sum();
        let _ = writeln!(
            out,
            "entries={} root_allomorphs={}",
            self.entries.len(),
            total_root_allos
        );

        // Strata (per-section counts).
        let _ = writeln!(out, "strata={}", self.strata.len());
        for (i, s) in self.strata.iter().enumerate() {
            let _ = writeln!(
                out,
                "  stratum[{i}] name={:?} order={:?} table={} prules={} mrules={} templates={} entries={}",
                s.name,
                s.mrule_order,
                s.table.0,
                s.prules.len(),
                s.mrules.len(),
                s.templates.len(),
                s.entries.len()
            );
        }

        // Registries.
        let _ = writeln!(out, "morphemes={}", self.morphemes.len());
        let _ = writeln!(out, "allomorphs={}", self.allomorph_owners.len());
        let _ = writeln!(out, "fs_interned={}", self.fs_interner.len());

        out
    }
}
