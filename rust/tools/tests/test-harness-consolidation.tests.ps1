. "$PSScriptRoot\_test-harness.ps1"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path

function Get-TestTargets {
    param([string]$Text)
    $targets = @()
    foreach ($table in [regex]::Matches($Text, '(?ms)^\[\[test\]\]\s*(?<body>.*?)(?=^\[\[|\z)')) {
        $name = [regex]::Match($table.Groups['body'].Value, '(?m)^name\s*=\s*"([^"]+)"\r?$')
        $path = [regex]::Match($table.Groups['body'].Value, '(?m)^path\s*=\s*"([^"]+)"\r?$')
        if ($name.Success -and $path.Success) {
            $targets += [PSCustomObject]@{ Name = $name.Groups[1].Value; Path = $path.Groups[1].Value }
        }
    }
    return $targets
}

function Get-TargetModuleImports {
    param([string]$HarnessPath)
    $imports = @()
    $pattern = '(?ms)^\s*#\[path\s*=\s*"(?<path>[^"]+)"\]\s*\r?\n\s*mod\s+(?<module>[A-Za-z_][A-Za-z0-9_]*)\s*;'
    foreach ($match in [regex]::Matches((Get-Content -Raw -LiteralPath $HarnessPath), $pattern)) {
        $full = [System.IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $HarnessPath) $match.Groups['path'].Value))
        $imports += [PSCustomObject]@{ Module = $match.Groups['module'].Value; Path = $full }
    }
    return $imports
}

function Get-RelativeTestPath {
    param([string]$TestsRoot, [string]$Path)
    [System.IO.Path]::GetRelativePath($TestsRoot, $Path).Replace('\', '/')
}

$crateSpecs = @(
    @{
        Name = 'pg-foma'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-foma'
        MinTargets = 2
        MaxTargets = 2
        ExpectedSourceNames = @(
            'all_fixtures_foma_analyzer_new_no_panic.rs'
            'candidate_filter_passes.rs'
            'f0_viability.rs'
            'f1_large_lexicon_gate.rs'
            'f2_junction_gate.rs'
            'f3_interdigitation_gate.rs'
            'f4_composite_gate.rs'
            'mbugwe_corpus_smoke_gate.rs'
            'phase_c_compounding.rs'
            'phase_c_strata_depth.rs'
            'pk1_precision_recall_invariance.rs'
        )
    }
    @{
        Name = 'pg-foma-backend'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-foma-backend'
        MinTargets = 2
        MaxTargets = 2
        ExpectedSourceNames = @(
            'admission_single_owner_gate.rs'
            'advice_catalog_contract.rs'
            'apply_path_refusal_gate.rs'
            'backend_accuracy_gate.rs'
            'backend_capability_cards_contract.rs'
            'backend_mechanism_graph.rs'
            'backend_optimizer_calibration.rs'
            'backend_promoted_fixtures.rs'
            'backend_runtime_cache_gate.rs'
            'backend_runtime_oracle_bound_gate.rs'
            'backend_scoreboard_gate.rs'
            'backend_seam_gate.rs'
            'backend_selection_contract.rs'
            'bare_root_compile_time_discharge.rs'
            'bistratal_overlapping_segment_representation_foma_analyzer_compiles.rs'
            'candidate_filter_contract.rs'
            'candidate_filter_fixture_weight.rs'
            'candidate_filter_model_check.rs'
            'candidate_filter_shadow_gate.rs'
            'cascade_admission_census.rs'
            'cascade_env_witness_gate.rs'
            'cascade_fuzz_gate.rs'
            'cascade_phon_edit_differential.rs'
            'cascade_query_gate.rs'
            'cascade_screen_agreement.rs'
            'cascade_screen_conformance_gate.rs'
            'cascade_sena_recall.rs'
            'cascade_w11_templates.rs'
            'cascade_w5_fuzz.rs'
            'cascade_w6_fuzz.rs'
            'cascade_w9_fuzz.rs'
            'circumfix_candidate_selection.rs'
            'circumfix_cross_product_and_infix_drop_candidate_selection.rs'
            'closure_unbounded_realizational.rs'
            'compound_identity_recovery.rs'
            'conformance_coverage_gate.rs'
            'cover_bistratal_overlapping_segment_representation.rs'
            'cover_compounding.rs'
            'cover_compounding_recursive_depth_bound.rs'
            'cover_mpr_groups.rs'
            'cover_multiple_application_chain.rs'
            'cover_realizational_morphology_constraints.rs'
            'cover_recursive_endocentric_compounding.rs'
            'cover_right_to_left_bounded_quantifier_rewrite.rs'
            'cover_subrule_morphosyntactic_gating.rs'
            'cover_unordered_morph_rules.rs'
            'coverage_citation_liveness.rs'
            'cross_table_root_respelling_gate.rs'
            'deletion_reduplication_exception_fixture.rs'
            'deterministic_eligibility_gate.rs'
            'envelope_agrees_with_compiler_gate.rs'
            'epenthesis_structural_route_containment.rs'
            'exercises_tag_liveness.rs'
            'f3_parity.rs'
            'f5_diacritics_gate.rs'
            'f6_reduplication_peel_chain_depth.rs'
            'faithfulness_coverage_gate.rs'
            'five_language_backend_reports_gate.rs'
            'flag_replace_scope.rs'
            'free_fluctuation_containment.rs'
            'grammar_health_publication_gate.rs'
            'grammar_semantics_owner_gate.rs'
            'health_finding_seam.rs'
            'late_structural_anchor_recall.rs'
            'mechanism_provider_gate.rs'
            'mentanukam_multiplicity_recovered_by_confirm.rs'
            'metathesis_across_morphs_gate.rs'
            'morphotactics_boundary_cleanup_slice.rs'
            'oracle_work_determinism_gate.rs'
            'orthogonal_basis_group_a.rs'
            'orthogonal_basis_group_b.rs'
            'parity_divergence_census.rs'
            'pattern_root_regex_route_gate.rs'
            'permanent_variant_refusals.rs'
            'phase_c_chain_scale.rs'
            'pk2_eliminate_flag_oracle.rs'
            'plan_interaction_coverage_gate.rs'
            'predicate_negative_witness_gate.rs'
            'process_morphology_route_gate.rs'
            'proposal_recall_gate.rs'
            'recursive_compound_spelling_gate.rs'
            'segment_natural_class_table_binding_discriminates.rs'
            'spelling_coverage_gate.rs'
            'strategy_aware_capability_gate.rs'
            'strategy_coverage_join_gate.rs'
            'structural_witness_gate.rs'
            'subrecipe_dossier_contract.rs'
            'trusted_selected_build_gate.rs'
            'typology_speedup.rs'
            'witnessed_strategy_coverage_gate.rs'
            'worker_execution_limits_contract.rs'
        )
    }
    @{
        Name = 'pg-fst'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-fst'
        MinTargets = 3
        MaxTargets = 3
        ExpectedSourceNames = @(
            'canonical_tilings.rs'
            'capture_state_bound.rs'
            'cost_order_independent.rs'
            'feasibility_prune.rs'
            'fst.rs'
            'group_end_mask.rs'
            'may_accept.rs'
            'register_cost.rs'
            'tail_cutoff.rs'
        )
    }
    @{
        Name = 'pg-parse'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-parse'
        MinTargets = 4
        MaxTargets = 4
        ExpectedSourceNames = @(
            'adhoc_affix_copies.rs'
            'adhoc_allomorph_copies.rs'
            'adhoc_fieldworks_witnesses.rs'
            'adhoc_morpheme_variant_copies.rs'
            'adjacent_copy_captures.rs'
            'analysis_order_gate.rs'
            'batch_determinism.rs'
            'batch_morph_spans.rs'
            'bracket_pattern_affix_form.rs'
            'cascade_hc_characterisation.rs'
            'cd_set_gate.rs'
            'clitic_template_state_gate.rs'
            'compound_split_skip_gate.rs'
            'conformance_fixtures_gate.rs'
            'copy_agreement_featureless.rs'
            'copy_alignment_optional.rs'
            'cross_table_metathesis_surface_match_gate.rs'
            'csharp_port_affix_process.rs'
            'csharp_port_affix_template.rs'
            'csharp_port_compounding.rs'
            'csharp_port_generation.rs'
            'csharp_port_lex_entry.rs'
            'csharp_port_metathesis.rs'
            'csharp_port_morpher.rs'
            'csharp_port_rewrite.rs'
            'disjunctive_recheck_gate.rs'
            'do_not_parse.rs'
            'early_root_lookup_gate.rs'
            'edge_prefilter_gate.rs'
            'effective_analysis_target.rs'
            'exact_analysis_fs_recall.rs'
            'featureless_modify_from_input.rs'
            'featureless_wide_class_rewrite.rs'
            'final_template_partial_root_gate.rs'
            'final_template_pruning_gate.rs'
            'free_fluctuation_gate.rs'
            'fw_metathesis.rs'
            'generate_morph_spans.rs'
            'guess_only_orchestration_gate.rs'
            'guesser_gate.rs'
            'infix_split_application_gate.rs'
            'lexical_lookup_matched_allomorph.rs'
            'lexical_pattern_trie_exclusion_gate.rs'
            'loader_n3_pattern_shapes_gate.rs'
            'lookup_replay_gate.rs'
            'merge_msas_conformance.rs'
            'merged_analyses_fs_generalization.rs'
            'metathesis_after_deletion.rs'
            'metathesis_allomorph_env_extent.rs'
            'metathesis_match_order.rs'
            'metathesis_prefix_right_env.rs'
            'mpr_pair_gate.rs'
            'optional_run_tilings.rs'
            'partials_preservation.rs'
            'perf_cold_warm_probe.rs'
            'phonology_gate.rs'
            'reduplication_gate.rs'
            'required_slot_shadow_gate.rs'
            'restricted_parse_gate.rs'
            'root_trie_gate.rs'
            'rules_fired.rs'
            'shadowed_allomorphs_gate.rs'
            'stats_collector_gate.rs'
            'supplied_overlay.rs'
            'template_analysis_conformance.rs'
            'trace_gate.rs'
            'trace_phon_gate.rs'
            'trace_rule_sequence_gate.rs'
            'trace_stop_reasons.rs'
            'trace_template_outcomes.rs'
            'truncate_morphotactic_identity.rs'
            'why_not_fieldworks_guids.rs'
            'word_timeout_gate.rs'
            'word_timeout_pathological_gate.rs'
            'work_cap_gate.rs'
            'work_cap_getter.rs'
            'xample_migration_differential_gate.rs'
            'zero_width_morph_identity.rs'
        )
    }
    @{
        Name = 'pg-rules'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-rules'
        MinTargets = 5
        MaxTargets = 5
        ExpectedSourceNames = @(
            'alpha_gate.rs'
            'analysis_syn_fs_gate.rs'
            'fst_probe.rs'
            'guessed_root_validity_gate.rs'
            'max_apps_gate.rs'
            'metathesis_gate.rs'
            'morph_gate.rs'
            'mpr_allocation.rs'
            'non_head_root_filter_gate.rs'
            'nonhead_resolution_gate.rs'
            'p7_segments_union_census.rs'
            'part1_checkpoint.rs'
            'redup_and_free_fluctuation_gate.rs'
            'rewrite_gate.rs'
            'rule_text_gate.rs'
            'shape_graph_heap.rs'
            'stats_gate.rs'
            'stratum_gate.rs'
            'synth_gate_order_gate.rs'
            'template_partial_gate.rs'
            'trail_cost.rs'
            'type_lane_gate.rs'
            'unapplied_rule_counts_reader_gate.rs'
            'validity_gate.rs'
        )
    }
    @{
        Name = 'pg-assess'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-assess'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'certification_ledger.rs'
            'duplicate_count_determinism.rs'
            'identity_projection.rs'
            'schema_conformance.rs'
        )
    }
    @{
        Name = 'pg-cli'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-cli'
        MinTargets = 4
        MaxTargets = 4
        ExpectedSourceNames = @(
            'agent_docs_resolve_gate.rs'
            'analyze_text_cli.rs'
            'authored_generate_request.rs'
            'batch_engine.rs'
            'build_context_provenance.rs'
            'compile_errors_contract.rs'
            'cost_cli.rs'
            'cost_measurement.rs'
            'default_dependency_closure.rs'
            'describe_inventory_gate.rs'
            'developer_flags_contract.rs'
            'diagnostic_trace.rs'
            'divergence_catalogue_gate.rs'
            'error_documents_cli.rs'
            'export_hc_xml.rs'
            'facts_command.rs'
            'fixture_pins_never_self_skip.rs'
            'four_grammar_recipe_evidence.rs'
            'frozen_batch_hard_links.rs'
            'fwdata_conformance_gate.rs'
            'fwdata_grammar_equivalence_gate.rs'
            'generate_batch_target.rs'
            'generate_underspecified_member.rs'
            'grammar_health_artifacts.rs'
            'grammar_health_shadowed.rs'
            'guesser_conformance_gate.rs'
            'inferred_segment_engine_parity_gate.rs'
            'ignored_tests_name_a_runner.rs'
            'motif_contract.rs'
            'recipe_optimize_continuation.rs'
            'recipe_optimize_timeout.rs'
            'reserved_word_boundary.rs'
            'result_cache_cli.rs'
            'rule_costs_cli.rs'
            'screen_affected_mutation.rs'
            'screen_cli.rs'
            'screen_query_cli.rs'
            'serve_effects.rs'
            'serve_generate.rs'
            'serve_inventory.rs'
            'serve_match.rs'
            'serve_protocol.rs'
            'serve_ready_diagnostics.rs'
            'skills_never_instruct_bare_cargo.rs'
            'slotted_suffix_left_environment.rs'
            'stats_manifest_roundtrip.rs'
            'stderr_lines_have_codes.rs'
            'stats_memory.rs'
            'underdefined_measurement_integrity_gate.rs'
            'underdefined_stored_keys_gate.rs'
            'usage_errors_cli.rs'
            'why_not_cli.rs'
            'wide_table_segment_identity.rs'
            'without_rules.rs'
        )
    }
    @{
        Name = 'pg-conformance-fixtures'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-conformance-fixtures'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'build_command_contract.rs'
            'case_set_schema.rs'
            'three_language_case_set_lock.rs'
        )
    }
    @{
        Name = 'pg-ffi'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-ffi'
        MinTargets = 2
        MaxTargets = 2
        ExpectedSourceNames = @(
            'abort_safety.rs'
            'ffi_transport_parity.rs'
            'generate_round_trip.rs'
            'grammar_load_panic_boundary.rs'
            'header_abi.rs'
            'json_api.rs'
            'parse_opts_gate.rs'
        )
    }
    @{
        Name = 'pg-fwdata'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-fwdata'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'compile_real_projects_gate.rs'
            'fixture_tests.rs'
            'fwbackup_tests.rs'
            'lean_import_parity.rs'
            'measured_import_parity.rs'
            'metathesis_import.rs'
            'real_projects.rs'
        )
    }
    @{
        Name = 'pg-grammar'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-grammar'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'affix_max_applications.rs'
            'circumfix_conditioning_parity.rs'
            'circumfix_inflection_classes.rs'
            'compile_refusal_gate.rs'
            'conversion_inventory_gate.rs'
            'lean_compile_parity.rs'
            'lossless_conversion_gate.rs'
            'measure_only_confinement_gate.rs'
            'merge_msas.rs'
            'p5_closure_property.rs'
            'process_allomorph_inflection_classes.rs'
        )
    }
    @{
        Name = 'pg-lexicon'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-lexicon'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'analysis_orchestration.rs'
            'class_catalog.rs'
            'classification.rs'
            'persistence_runtime.rs'
            'supplied_store.rs'
        )
    }
    @{
        Name = 'pg-realize'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-realize'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'n0_gloss_gate.rs'
            'n1_ir_gate.rs'
            'n2_realize_gate.rs'
        )
    }
)

foreach ($spec in $crateSpecs) {
    $packageRoot = $spec.PackageRoot
    $testsRoot = Join-Path $packageRoot 'tests'
    $manifestPath = Join-Path $packageRoot 'Cargo.toml'
    $cargoToml = Get-Content -Raw -LiteralPath $manifestPath
    $targets = @(Get-TestTargets $cargoToml)

    Test-Case "$($spec.Name) declares its explicit integration-test target range" {
        Assert-True ($targets.Count -ge $spec.MinTargets -and $targets.Count -le $spec.MaxTargets) `
            "expected $($spec.MinTargets)–$($spec.MaxTargets) explicit [[test]] targets, got $($targets.Count)"
        Assert-True ($cargoToml -match '(?ms)^\[package\]\s*(?:(?!^\[).)*?^autotests\s*=\s*false\s*$') `
            'Cargo must disable implicit integration-test discovery'
    }

    Test-Case "$($spec.Name) has unique existing explicit target paths" {
        Assert-True ($targets.Count -gt 0) 'Cargo manifest has no explicit integration-test targets'
        $duplicateNames = @($targets | Group-Object Name | Where-Object Count -gt 1 | ForEach-Object Name)
        $duplicatePaths = @($targets | Group-Object Path | Where-Object Count -gt 1 | ForEach-Object Name)
        $missingPaths = @($targets | Where-Object {
            -not (Test-Path -LiteralPath (Join-Path $packageRoot $_.Path))
        } | ForEach-Object Path)
        Assert-Equal 0 $duplicateNames.Count "duplicate Cargo test target names: $($duplicateNames -join ', ')"
        Assert-Equal 0 $duplicatePaths.Count "duplicate Cargo test target paths: $($duplicatePaths -join ', ')"
        Assert-Equal 0 $missingPaths.Count "Cargo test targets point at missing files: $($missingPaths -join ', ')"
    }

    Test-Case "$($spec.Name) maps every original source exactly once" {
        $expectedSourceNames = @($spec.ExpectedSourceNames)
        $actualSourceNames = @(Get-ChildItem -LiteralPath $testsRoot -File -Filter '*.rs' |
            ForEach-Object Name | Sort-Object)
        $missingSources = @($expectedSourceNames | Where-Object { $actualSourceNames -notcontains $_ })
        $extraSources = @($actualSourceNames | Where-Object { $expectedSourceNames -notcontains $_ })
        Assert-Equal 0 $missingSources.Count "original source inventory lost files: $($missingSources -join ', ')"
        Assert-Equal 0 $extraSources.Count "unreviewed root-level test sources: $($extraSources -join ', ')"

        $expectedModules = @($expectedSourceNames | ForEach-Object {
            [System.IO.Path]::GetFullPath((Join-Path $testsRoot $_))
        })
        $imports = @()
        foreach ($target in $targets) {
            $targetPath = [System.IO.Path]::GetFullPath((Join-Path $packageRoot $target.Path))
            if ($expectedModules -contains $targetPath) {
                $imports += [PSCustomObject]@{ Target = $target.Name; Module = '<target>'; Path = $targetPath }
            } else {
                $imports += @(Get-TargetModuleImports $targetPath | ForEach-Object {
                    [PSCustomObject]@{ Target = $target.Name; Module = $_.Module; Path = $_.Path }
                })
            }
        }

        $expectedPaths = @($expectedModules | Sort-Object -Unique)
        $actualPaths = @($imports | ForEach-Object Path)
        $missing = @($expectedPaths | Where-Object { $actualPaths -notcontains $_ })
        $extra = @($imports | Where-Object {
            $expectedPaths -notcontains $_.Path -or -not (Test-Path -LiteralPath $_.Path)
        })
        $sharedPaths = @(@($spec.SharedSourceNames) | Where-Object { $_ } | ForEach-Object {
            [System.IO.Path]::GetFullPath((Join-Path $testsRoot $_))
        })
        $duplicates = @($imports | Group-Object Path | Where-Object { $_.Count -gt 1 -and $sharedPaths -notcontains $_.Name })
        $missingText = @($missing | ForEach-Object { Get-RelativeTestPath $testsRoot $_ })
        $extraText = @($extra | ForEach-Object {
            "$($_.Target):$($_.Module) -> $(Get-RelativeTestPath $testsRoot $_.Path)"
        })
        $duplicateText = @($duplicates | ForEach-Object {
            "$(Get-RelativeTestPath $testsRoot $_.Name) imported $($_.Count) times"
        })

        Assert-Equal 0 $missingText.Count `
            "missing source mappings: $($missingText -join ', '); duplicate/extra mappings: $($duplicateText + $extraText -join ', ')"
        Assert-Equal 0 ($duplicateText.Count + $extraText.Count) `
            "duplicate/extra source mappings: $($duplicateText + $extraText -join ', '); missing mappings: $($missingText -join ', ')"
    }
}

. "$PSScriptRoot\..\_common.ps1"
$backendTestsRoot = Join-Path $repoRoot 'rust\crates\pg-foma-backend\tests'
$fomaTestsRoot = Join-Path $repoRoot 'rust\crates\pg-foma\tests'
Test-Case 'an absorbed backend test-file stem resolves to its harness and module' {
    $r = Resolve-HarnessTestTarget -TestsDir $backendTestsRoot -TestTarget 'cover_subrule_morphosyntactic_gating'
    Assert-True ($null -ne $r) 'an absorbed stem must resolve'
    Assert-Equal 'cover_subrule_morphosyntactic_gating' $r.Module
    Assert-True (Test-Path (Join-Path $backendTestsRoot "harnesses\$($r.Target).rs")) 'the resolved target must be a harness'
}
Test-Case 'a standalone compiler target still resolves to itself' {
    Assert-Equal $null (Resolve-HarnessTestTarget -TestsDir $backendTestsRoot -TestTarget 'typology_speedup') 'a standalone target stays itself'
}

Write-TestSummary
