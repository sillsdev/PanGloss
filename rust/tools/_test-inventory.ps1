# A root-level tests/*.rs missing from ExpectedSourceNames or from a harness fails CI, and pg.ps1 refuses it first.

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

function Get-TestSourceCrateSpecs {
    param([Parameter(Mandatory)][string]$RepoRoot)
    $repoRoot = $RepoRoot
    return @(
    @{
        Name = 'pg-cascade-gates'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-cascade-gates'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'cascade_admission_census.rs'
            'cascade_env_witness_gate.rs'
            'cascade_fuzz_gate.rs'
            'cascade_joint_close.rs'
            'cascade_phon_edit_differential.rs'
            'cascade_query_gate.rs'
            'cascade_query_head_conformance_sweep.rs'
            'cascade_screen_agreement.rs'
            'cascade_screen_conformance_gate.rs'
            'cascade_template_stage.rs'
            'cascade_sena_recall.rs'
            'cascade_w11_templates.rs'
            'cascade_w5_fuzz.rs'
            'cascade_w6_fuzz.rs'
            'cascade_w9_fuzz.rs'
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
            'compile_load_differential.rs'
            'compound_member_features.rs'
            'compound_nonhead_prod_restriction_gate.rs'
            'compound_nonhead_stem_name.rs'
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
            'deletion_unapplication_pruning.rs'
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
            'slot_clitic_multiple_application.rs'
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
            'zero_width_root_morph.rs'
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
            'compound_recorder_gate.rs'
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
            'phonetic_candidates.rs'
            'phonetic_pairs.rs'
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
        Name = 'pg-analyzer'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-analyzer'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'analyze_text.rs'
            'dictionary_packs.rs'
            'language_detection.rs'
            'wordmaker_parity.rs'
        )
    }
    @{
        Name = 'pg-assess'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-assess'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'certification_ledger.rs'
            'identity_projection.rs'
            'schema_conformance.rs'
        )
    }
    @{
        Name = 'pg-cli'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-cli'
        MinTargets = 2
        MaxTargets = 2
        ExpectedSourceNames = @(
            'analyze_text_cli.rs'
            'authored_generate_request.rs'
            'batch_engine.rs'
            'batch_screen_first.rs'
            'broken_pipe.rs'
            'build_context_provenance.rs'
            'compile_errors_contract.rs'
            'cost_cli.rs'
            'cost_measurement.rs'
            'deletion_pruning_cli.rs'
            'describe_inventory_gate.rs'
            'diagnostic_trace.rs'
            'engine_inputs_gate.rs'
            'error_documents_cli.rs'
            'export_hc_xml.rs'
            'facts_command.rs'
            'frozen_batch_hard_links.rs'
            'fwdata_conformance_gate.rs'
            'fwdata_grammar_equivalence_gate.rs'
            'analysis_facts.rs'
            'generate_batch_target.rs'
            'generate_underspecified_member.rs'
            'grammar_health_artifacts.rs'
            'grammar_health_shadowed.rs'
            'guesser_conformance_gate.rs'
            'import_fieldworks_words_cli.rs'
            'inferred_segment_engine_parity_gate.rs'
            'keyboard_cost_table_cli.rs'
            'morpheme_stats_cli.rs'
            'motif_contract.rs'
            'pack_roundtrip.rs'
            'reserved_word_boundary.rs'
            'result_cache_cli.rs'
            'rule_costs_cli.rs'
            'scratch_support.rs'
            'screen_affected_mutation.rs'
            'screen_cli.rs'
            'screen_queries_schema.rs'
            'screen_query_cli.rs'
            'serve_dictionary_refusal.rs'
            'serve_document_stats.rs'
            'serve_effects.rs'
            'serve_generate.rs'
            'serve_grammar_id.rs'
            'serve_inventory.rs'
            'serve_match.rs'
            'serve_protocol.rs'
            'serve_ready_diagnostics.rs'
            'serve_transcripts.rs'
            'service_parity.rs'
            'slotted_suffix_left_environment.rs'
            'speller_measure.rs'
            'spelling_marks_cli.rs'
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
        Name = 'pg-facts'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-facts'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'adhoc_facts.rs'
            'authored_facts.rs'
            'complex_form_facts.rs'
            'compound_facts.rs'
            'environment_facts.rs'
            'environment_side_facts.rs'
            'format_doc_parity.rs'
            'gate_facts.rs'
            'object_state_facts.rs'
            'process_allomorph_facts.rs'
            'publication_facts.rs'
            'rule_facts.rs'
            'schema_facts.rs'
            'statement_reference_facts.rs'
            'stats_facts.rs'
            'stem_name_facts.rs'
            'template_facts.rs'
            'uppercase_guid_facts.rs'
        )
    }
    @{
        Name = 'pg-ffi'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-ffi'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'grammar_load_panic_boundary.rs'
            'header_abi.rs'
            'json_api.rs'
            'service_transcripts.rs'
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
            'ws_snapshot_digest.rs'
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
            'compile_self_opaquing.rs'
            'conversion_inventory_gate.rs'
            'lean_compile_parity.rs'
            'lossless_conversion_gate.rs'
            'measure_only_confinement_gate.rs'
            'merge_msas.rs'
            'named_strata_move_rule.rs'
            'p5_closure_property.rs'
            'process_allomorph_inflection_classes.rs'
        )
    }
    @{
        Name = 'pg-keyboard'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-keyboard'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'kmx.rs'
            'tables.rs'
        )
    }
    @{
        Name = 'pg-lexicon'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-lexicon'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'generation_orchestration.rs'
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
        )
    }
    @{
        Name = 'pg-repo-guards'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-repo-guards'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'agent_docs_resolve_gate.rs'
            'default_dependency_closure.rs'
            'divergence_catalogue_gate.rs'
            'fixture_pins_never_self_skip.rs'
            'ignored_tests_name_a_runner.rs'
            'skills_never_instruct_bare_cargo.rs'
        )
    }
    @{
        Name = 'pg-service'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-service'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'build_script_worktree.rs'
            'check.rs'
            'check_sentence_lid.rs'
            'classify.rs'
            'dependency_graph.rs'
            'dictionaries.rs'
            'document_stats.rs'
            'handle.rs'
            'inputs_stamp.rs'
            'keyboard_table.rs'
            'lexicon.rs'
            'lexicon_search.rs'
            'multi_grammar.rs'
            'schema_drift.rs'
            'screen_stop.rs'
            'segment.rs'
            'stems.rs'
            'stems_rank.rs'
            'supplied_readings.rs'
            'suggest.rs'
            'suggest_marks.rs'
            'suggest_order_golden.rs'
            'suggest_weights.rs'
            'templates.rs'
            'text_policy.rs'
            'transcripts.rs'
            'verdict.rs'
            'word_lists.rs'
        )
    }
    @{
        Name = 'pg-wasm'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-wasm'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'mpr_allocation.rs'
            'service_transcripts.rs'
            'session_cancel.rs'
            'session_limits.rs'
            'session_packs.rs'
            'session_transcripts.rs'
            'wasm_excludes_compiler.rs'
        )
    }
    @{
        Name = 'pg-worker-containment'
        PackageRoot = Join-Path $repoRoot 'rust\crates\pg-worker-containment'
        MinTargets = 1
        MaxTargets = 1
        ExpectedSourceNames = @(
            'linux_containment.rs'
            'windows_containment.rs'
        )
    }
)
}

function Get-TestSourceMappingProblems {
    # Each problem is one line that names the file and the exact edit; an empty result means the crate's inventory is consistent.
    param([Parameter(Mandatory)]$Spec, [Parameter(Mandatory)][string]$InventoryPath)
    $packageRoot = $Spec.PackageRoot
    $testsRoot = Join-Path $packageRoot 'tests'
    $targets = @(Get-TestTargets (Get-Content -Raw -LiteralPath (Join-Path $packageRoot 'Cargo.toml')))
    $expectedSourceNames = @($Spec.ExpectedSourceNames)
    $actualSourceNames = @(Get-ChildItem -LiteralPath $testsRoot -File -Filter '*.rs' | ForEach-Object Name | Sort-Object)
    $problems = @()
    foreach ($name in @($expectedSourceNames | Where-Object { $actualSourceNames -notcontains $_ })) {
        $problems += "$($Spec.Name): '$name' is listed in ExpectedSourceNames but rust/crates/$($Spec.Name)/tests/$name does not exist; remove the entry from $InventoryPath"
    }
    foreach ($name in @($actualSourceNames | Where-Object { $expectedSourceNames -notcontains $_ })) {
        $problems += "$($Spec.Name): unreviewed root-level test source rust/crates/$($Spec.Name)/tests/$name; add the line '$name' to the ExpectedSourceNames of the '$($Spec.Name)' entry in $InventoryPath, and import it with #[path] mod from one of its harness files under tests/harnesses/"
    }
    $expectedModules = @($expectedSourceNames | ForEach-Object { [System.IO.Path]::GetFullPath((Join-Path $testsRoot $_)) })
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
    $sharedPaths = @(@($Spec.SharedSourceNames) | Where-Object { $_ } | ForEach-Object {
        [System.IO.Path]::GetFullPath((Join-Path $testsRoot $_))
    })
    foreach ($path in @($expectedPaths | Where-Object { $actualPaths -notcontains $_ })) {
        $problems += "$($Spec.Name): missing source mapping for $(Get-RelativeTestPath $testsRoot $path); no harness imports it (add '#[path = ...] mod ...;' to a harness listed in Cargo.toml [[test]])"
    }
    foreach ($group in @($imports | Group-Object Path | Where-Object { $_.Count -gt 1 -and $sharedPaths -notcontains $_.Name })) {
        $problems += "$($Spec.Name): $(Get-RelativeTestPath $testsRoot $group.Name) imported $($group.Count) times"
    }
    foreach ($bad in @($imports | Where-Object { $expectedPaths -notcontains $_.Path -or -not (Test-Path -LiteralPath $_.Path) })) {
        $problems += "$($Spec.Name): $($bad.Target):$($bad.Module) -> $(Get-RelativeTestPath $testsRoot $bad.Path) is not in ExpectedSourceNames or does not exist"
    }
    return $problems
}
