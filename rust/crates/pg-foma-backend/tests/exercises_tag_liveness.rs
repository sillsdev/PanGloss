//! Validates generic construct tags and predicate-owned variant tags in fixture words.

use std::collections::BTreeSet;

use pg_conformance_fixtures::discover;

/// Parses the suite's `constructs.txt`, its `labels.tsv` child labels (first column) and the staging root's own (`conformance-staging/constructs.txt`) row ids (one per line, `#`-comments and blank lines ignored); a line parser only, not a second fixture-discovery implementation.
fn known_construct_ids() -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for path in [
        pg_conformance_fixtures::suite_root().join("constructs.txt"),
        pg_conformance_fixtures::staging_root().join("constructs.txt"),
    ] {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        ids.extend(
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_string),
        );
    }
    let labels = pg_conformance_fixtures::suite_root().join("labels.tsv");
    let text = std::fs::read_to_string(&labels)
        .unwrap_or_else(|e| panic!("read {}: {e}", labels.display()));
    ids.extend(
        text.lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split('\t').next())
            .map(str::to_string),
    );
    for predicate in pg_foma::capability::default_registry().predicates() {
        ids.extend(predicate.variants().iter().map(|v| v.id().to_string()));
    }
    ids
}

/// Every word and parse tag must name a generic construct or a predicate-owned variant.
#[test]
fn every_exercises_tag_is_a_known_construct_id() {
    let known = known_construct_ids();
    assert!(
        !known.is_empty(),
        "constructs.txt parsed to zero rows -- the file moved, or the blank-line/`#`-comment \
         parsing rule broke; this gate cannot be trusted to check anything in that state"
    );

    let mut checked = 0usize;
    let mut offenders: Vec<String> = Vec::new();

    for f in discover() {
        let words_yaml = f.load_words_yaml();
        for w in &words_yaml.words {
            for tag in &w.exercises {
                checked += 1;
                if !known.contains(tag) {
                    offenders.push(format!(
                        "{} word {:?}: exercises tag {:?} is not a construct or variant id",
                        f.label(),
                        w.word,
                        tag
                    ));
                }
            }
            for p in &w.parses {
                for tag in &p.exercises {
                    checked += 1;
                    if !known.contains(tag) {
                        offenders.push(format!(
                            "{} word {:?} parse (signature {:?}): exercises tag {:?} is not a \
                             construct or variant id",
                            f.label(),
                            w.word,
                            p.signature,
                            tag
                        ));
                    }
                }
            }
        }
    }

    assert!(
        checked > 0,
        "scanned zero exercises: tags across both discovery roots -- the words.yaml schema or \
         field name changed and this gate went vacuous, which is worse than a failure (it would \
         silently stop protecting the coverage cross-check); see this file's own top-doc for why"
    );
    assert!(
        offenders.is_empty(),
        "{} exercises: tag(s) do not match a conformance/constructs.txt row id or an \
         owning capability predicate's variant id. Fix each unknown tag:\n  {}",
        offenders.len(),
        offenders.join("\n  ")
    );
}
