#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! Compiles the real Sena 3 / Amharic FieldWorks projects through `compile_project_with`, unlike `real_projects.rs` which only imports.

use std::path::PathBuf;

use pg_grammar::compile::{CompileOptions, SemanticLossPolicy};

fn project_fwdata(project_dir_name: &str) -> Option<PathBuf> {
    let base = std::env::var("PANGLOSS_FW_PROJECTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(r"C:\Users\johnm\Documents\repos\FieldWorks\DistFiles\Projects")
        });
    let path = base
        .join(project_dir_name)
        .join(format!("{project_dir_name}.fwdata"));
    path.exists().then_some(path)
}

/// `MeasureOnly` returns measurements while retaining fatal evidence; it does not admit production output.
fn compile_and_report(project_dir_name: &str, max_ambiguous: usize, max_unresolved: usize) {
    let Some(path) = project_fwdata(project_dir_name) else {
        eprintln!("skipping {project_dir_name}: FieldWorks checkout not present");
        return;
    };
    let (snap, _report) = pg_fwdata::import_file(&path).expect("must import");
    let out = pg_grammar::compile_project_with(
        &snap,
        CompileOptions {
            semantic_loss: SemanticLossPolicy::MeasureOnly,
        },
    )
    .expect("MeasureOnly never refuses");

    eprintln!(
        "{project_dir_name}: inferred_segments={} inferred_boundaries={} unresolved_uses={} \
         ambiguous_uses={} total_issues={}",
        out.substrate.inferred_segments.len(),
        out.substrate.inferred_boundaries.len(),
        out.substrate.unresolved_uses.len(),
        out.substrate.ambiguous_uses.len(),
        out.issues.len(),
    );
    for seg in &out.substrate.inferred_segments {
        eprintln!(
            "  inferred segment: {:?} ({:?})",
            seg.representation, seg.evidence
        );
    }
    for boundary in &out.substrate.inferred_boundaries {
        eprintln!(
            "  inferred boundary: {:?} ({:?})",
            boundary.representation, boundary.evidence
        );
    }
    for source in &out.substrate.ambiguous_uses {
        eprintln!("  ambiguous: {:?} {}", source.kind, source.id);
    }

    let expected_environments: &[(&str, &str)] = if project_dir_name == "Sena 3" {
        &[
            ("048b5c62-2988-4766-9de5-9b9780cbf246", "/_~[V]"),
            ("3eacba77-b996-4801-878f-b91b4b74dd29", "/~_[V]"),
            ("b7402c94-1f44-4f2e-8be9-18081a855510", "/#~_"),
        ]
    } else {
        &[]
    };
    let mut environment_ambiguities: Vec<&str> = out
        .substrate
        .ambiguous_uses
        .iter()
        .filter(|source| source.kind == pg_snapshot::FwClass::PhEnvironment)
        .map(|source| source.id.as_str())
        .collect();
    environment_ambiguities.sort_unstable();
    let mut expected_ids: Vec<&str> = expected_environments.iter().map(|(id, _)| *id).collect();
    expected_ids.sort_unstable();
    assert_eq!(
        environment_ambiguities, expected_ids,
        "selected environment evidence changed"
    );
    for (id, representation) in expected_environments {
        let environment = snap
            .phonology
            .environments
            .iter()
            .find(|env| env.guid == *id)
            .unwrap();
        assert_eq!(
            environment
                .representation
                .split_whitespace()
                .collect::<String>(),
            *representation
        );
        assert!(
            out.issues.iter().any(|issue| issue.code
                == pg_snapshot::ImportWarningCode::EnvironmentInvalid
                && issue
                    .source
                    .as_ref()
                    .is_some_and(|source| source.kind == pg_snapshot::FwClass::PhEnvironment
                        && source.id == *id)),
            "environment {id} must report its invalid expression"
        );
    }
    if !expected_environments.is_empty() {
        assert!(!out
            .substrate
            .inferred_segments
            .iter()
            .any(|segment| segment.representation == "~"));
        let production = pg_grammar::compile_project_with(&snap, CompileOptions::default()).expect(
            "FieldWorks ignores invalid environment expressions without refusing the language",
        );
        assert!(production.issues.iter().all(|issue| !issue.fatal));
        assert!(!production
            .substrate
            .inferred_segments
            .iter()
            .any(|segment| segment.representation == "~"));
        for (id, _) in expected_environments {
            assert!(
                production.issues.iter().any(|issue| {
                    !issue.fatal
                        && issue.code == pg_snapshot::ImportWarningCode::EnvironmentInvalid
                        && issue.source.as_ref().is_some_and(|source| {
                            source.kind == pg_snapshot::FwClass::PhEnvironment && source.id == *id
                        })
                }),
                "environment {id} must retain nonfatal invalid-expression evidence"
            );
            let warning = production
                .warnings
                .iter()
                .find(|warning| {
                    warning.code == pg_snapshot::ImportWarningCode::EnvironmentInvalid.wire()
                        && warning.subjects.iter().any(|subject| {
                            subject.class == pg_snapshot::FwClass::PhEnvironment
                                && subject.guid.as_deref() == Some(*id)
                        })
                })
                .unwrap_or_else(|| panic!("environment {id} must reach the authoring report"));
            let finding =
                pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic::from_import_warning(warning);
            assert_eq!(finding.level, pg_snapshot::DiagnosticLevel::Warning);
            assert!(finding
                .guidance
                .as_deref()
                .is_some_and(|guidance| guidance.contains("Grammar > Environments")));
        }
    }

    let form_ambiguities = out
        .substrate
        .ambiguous_uses
        .iter()
        .filter(|source| source.kind != pg_snapshot::FwClass::PhEnvironment)
        .count();
    // The existing form population retains its ceiling; newly measured environments have exact witnesses above.
    assert!(
        form_ambiguities <= max_ambiguous,
        "{project_dir_name}: form ambiguities grew to {form_ambiguities} (ratchet: {max_ambiguous})",
    );
    assert!(
        out.substrate.unresolved_uses.len() <= max_unresolved,
        "{project_dir_name}: unresolved_uses grew to {} (ratchet: {max_unresolved})",
        out.substrate.unresolved_uses.len()
    );
}

#[test]
fn sena3_compiles_through_compile_project_with() {
    // Ratchet baseline (post substrate-probe/builder segmenter-agreement fix): 9 of the previous 18 were false positives from `substrate::complete`'s probe skipping Boundary-kind matches a real builder accepts (see `substrate`'s module doc); the remaining 9 ambiguous are `:` (LDML's separate "punctuation" exemplar type, never the main set) and `_` (not in any LDML exemplar type), 0 unresolved.
    compile_and_report("Sena 3", 9, 0);
}

#[test]
fn amharic_compiles_through_compile_project_with() {
    compile_and_report("Amharic", 0, 0);
}
