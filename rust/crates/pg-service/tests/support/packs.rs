//! The Hunspell packs a transcript's `# dictionary:` header names, loaded the way `serve --dictionary` loads them.

/// The pack `<crate>/<prefix>.{aff,dic,pgdict.json}` for `language`, read the way `pangloss serve --dictionary` reads it.
pub fn load_pack(
    crate_dir: &std::path::Path,
    language: &str,
    prefix: &str,
) -> pg_analyzer::DictionaryPack {
    let read = |ext: &str| {
        std::fs::read_to_string(crate_dir.join(format!("{prefix}.{ext}"))).expect("the pack file")
    };
    let (aff, dic, manifest) = (read("aff"), read("dic"), read("pgdict.json"));
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest).expect("the manifest is JSON");
    let pack = pg_analyzer::DictionaryPack::new(
        pg_analyzer::DictionaryIdentity {
            language: language.into(),
            source_id: prefix.into(),
            source_sha256: "00".repeat(32),
            version: manifest["version"].as_str().unwrap().into(),
            licence: manifest["licence"].as_str().unwrap().into(),
        },
        &aff,
        &dic,
    )
    .expect("the pack loads");
    match manifest["max_edit_distance"].as_u64() {
        Some(most) => pack.with_max_edit_distance(most as usize),
        None => pack,
    }
}
