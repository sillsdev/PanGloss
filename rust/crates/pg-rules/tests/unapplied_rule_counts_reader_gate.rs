//! Reader-audit trip-wire: the state key saturates rule counts at `max_apps`, so a consuming reader must not tell counts above it apart.

#[test]
fn rule_counts_has_no_reader_outside_the_state_key_and_the_max_apps_gate() {
    // Every production file of the stratum module, found by walking its directory; test files are not readers.
    let stratum_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/stratum");
    let mut stratum_src = include_str!("../src/stratum.rs").to_owned();
    let mut dirs = vec![stratum_dir];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("the stratum directory is readable") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with("_tests.rs"))
            {
                stratum_src.push_str(&std::fs::read_to_string(&path).expect("a source file"));
            }
        }
    }
    let morph_src = include_str!("../src/morph.rs");
    let key_src = include_str!("../src/analysis_state_key.rs");
    let key_src = key_src
        .split("#[cfg(test)]")
        .next()
        .expect("split yields the text before the tests");
    let count = |src: &str| {
        src.matches("count_of(").count()
            + src.matches(".rule_counts()").count()
            + src.matches(".counted_rules()").count()
    };

    assert_eq!(
        count(morph_src),
        0,
        "morph.rs must never read rule counts -- analysis rule application reads them only \
         through the stratum module's max_apps gate"
    );
    assert_eq!(
        count(&stratum_src),
        1,
        "apply_one_mrule reads rule counts once and reuses `prior_apps` for the `>= max_apps` \
         gate and the affix no-op cut at FieldWorks' ceiling (which only acts below `max_apps`, \
         where the key keeps counts apart). A changed count means a reader appeared or \
         disappeared -- audit by hand whether the state key's max_apps saturation \
         (`crate::analysis_state_key`'s module doc) is still recall-safe before updating this \
         number."
    );
    assert_eq!(
        count(key_src),
        3,
        "analysis_state_key.rs reads rule counts three times: `key_of` builds the saturated \
         counts (1) and `matches_word` compares a stored word against them in both directions \
         (2). Both saturate at max_apps; a new reader here must too."
    );
}
