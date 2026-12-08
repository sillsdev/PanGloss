//! Output-path collision checks: which paths a command may write without overwriting another of its own files.

use std::fs;

pub(crate) fn path_key(path: &std::path::Path) -> std::path::PathBuf {
    if path.exists() {
        return fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    }
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let parent = if parent.is_absolute() {
        parent.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(parent)
    };
    let parent = fs::canonicalize(&parent).unwrap_or(parent);
    parent.join(path.file_name().unwrap_or_default())
}

pub(crate) fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    if left == right {
        return true;
    }
    // A hard link gives one file two paths, so existing files are compared by identity, not spelling.
    if let (Some(left_id), Some(right_id)) = (
        pg_worker_containment::file_identity(left),
        pg_worker_containment::file_identity(right),
    ) {
        return left_id == right_id;
    }
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Refuses a TSV output path that would overwrite the grammar or the word list.
pub(crate) fn reject_tsv_path_collisions(
    grammar_path: &str,
    words_path: &str,
    out_path: &str,
) -> Result<(), String> {
    let out_key = path_key(std::path::Path::new(out_path));
    for (label, path) in [("grammar", grammar_path), ("word list", words_path)] {
        if same_path(&out_key, &path_key(std::path::Path::new(path))) {
            return Err(format!(
                "<out.tsv> path cannot overwrite {label} path: {out_path}"
            ));
        }
    }
    Ok(())
}

pub(crate) fn reject_analysis_path_collisions(
    grammar_path: &str,
    words_path: &str,
    out_path: Option<&str>,
    analyses_path: &str,
    cache_path: Option<&str>,
) -> Result<(), String> {
    let analyses_key = path_key(std::path::Path::new(analyses_path));
    for (label, path) in [
        ("grammar", Some(grammar_path)),
        ("word list", Some(words_path)),
        ("TSV output", out_path),
    ]
    .into_iter()
    .filter_map(|(label, path)| Some((label, path?)))
    {
        let other_key = path_key(std::path::Path::new(path));
        if same_path(&analyses_key, &other_key) {
            return Err(format!(
                "--analyses path cannot overwrite {label} path: {analyses_path}"
            ));
        }
    }
    if let Some(cache_path) = cache_path {
        let cache_key = path_key(std::path::Path::new(cache_path));
        if same_path(&analyses_key, &cache_key) {
            return Err(format!(
                "--analyses path cannot overwrite stats cache path: {analyses_path}"
            ));
        }
    }
    Ok(())
}

pub(crate) fn reject_frozen_stats_path_collisions(
    grammar_path: &str,
    words_path: &str,
    out_path: Option<&str>,
    analyses_path: Option<&str>,
    cache_path: &str,
    manifest_path: &str,
) -> Result<(), String> {
    let mut paths = vec![
        ("grammar", grammar_path),
        ("word list", words_path),
        ("stats cache", cache_path),
        ("stats manifest", manifest_path),
    ];
    if let Some(out_path) = out_path {
        paths.push(("TSV output", out_path));
    }
    if let Some(analyses_path) = analyses_path {
        paths.push(("analyses output", analyses_path));
    }
    for (index, (label, path)) in paths.iter().enumerate() {
        let key = path_key(std::path::Path::new(path));
        for (other_label, other_path) in paths.iter().skip(index + 1) {
            if same_path(&key, &path_key(std::path::Path::new(other_path))) {
                return Err(format!(
                    "stats manifest path collision: {label} and {other_label} resolve to the same path"
                ));
            }
        }
    }
    Ok(())
}
