//! Streamed, buffered, chunked and staged runs: writing words through a run and replaying them.

use super::*;

#[test]
fn streamed_run_matches_slice_flush_row_for_row_in_both_schemas() {
    for version in [schema::SCHEMA_VERSION, schema::COMPACT_SCHEMA_VERSION] {
        let open = || {
            StatsCache::open_on_version(Connection::open_in_memory().unwrap(), "hash-a", version)
                .unwrap()
                .cache
        };
        let mut baseline = open();
        let mut observed = sample_word("apu");
        observed.facts[0].allomorph = Some(StructuralLocator::new("allo-a", "Allomorph A"));
        observed.facts[0].morpheme = Some(StructuralLocator::new("morph-a", "Morpheme A"));
        observed.gates = Some(vec![GateRecord {
            object_key: "entry-a".into(),
            object_kind: ObjectKind::LexEntry,
            object_label: "Entry A".into(),
            identity_quality: IdentityQuality::Authored,
            morpheme: Some(StructuralLocator::new("morpheme-a", "Morpheme A")),
            feature_key: "exception-guid".into(),
            feature_kind: "mpr".into(),
            feature_label: "Exception".into(),
            mode: "excluded".into(),
            passed: 7,
            blocked: 3,
        }]);
        let mut unmeasured = sample_word("apa");
        unmeasured.gates = None;
        let words = vec![observed.clone(), unmeasured, observed];
        baseline.flush(&sample_run(), &words).unwrap();
        let counts: (u64, u64) = baseline
            .connection()
            .query_row("SELECT passed,blocked FROM gate_fact", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(counts, (7, 3));
        let mut writer = open().into_run(&sample_run()).unwrap();
        for word in &words {
            writer.write_word(word).unwrap();
            let stored: u64 = writer
                .cache
                .connection()
                .query_row("SELECT COUNT(*) FROM fact", [], |r| r.get(0))
                .unwrap();
            assert!(stored > 0, "facts must reach SQLite before finish");
        }
        let (streamed, _) = writer.finish().unwrap();
        assert_same_rows(&baseline, &streamed);
        for capacity in [1, 4 * 1024 * 1024] {
            let mut buffer = StatsRunBuffer::with_capacity(capacity);
            for word in &words {
                buffer.write_word(word).unwrap();
            }
            buffer.encoder().unwrap().flush().unwrap();
            assert_eq!(
                buffer.encoder().unwrap().get_ref().get_ref().is_rolled(),
                capacity == 1
            );
            let (buffered, _) = buffer.flush(open(), &sample_run()).unwrap();
            assert_same_rows(&baseline, &buffered);
        }
    }
}

fn assert_same_rows(baseline: &StatsCache, streamed: &StatsCache) {
    for table in [
        "run",
        "word",
        "object",
        "stratum",
        "allomorph",
        "morpheme",
        "fact",
        "feature",
        "gate_fact",
        "cache_identity",
    ] {
        let read = |cache: &StatsCache| {
            let mut statement = cache
                .connection()
                .prepare(&format!("SELECT * FROM {table} ORDER BY 1"))
                .unwrap();
            let columns = statement.column_count();
            statement
                .query_map([], |r| {
                    (0..columns)
                        .map(|i| r.get::<_, rusqlite::types::Value>(i))
                        .collect::<Result<Vec<_>, _>>()
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(read(baseline), read(streamed), "{table}");
    }
}

#[test]
fn atomic_chunks_keep_run_ids_totals_and_last_observation_in_order() {
    let open = || StatsCache::open_in_memory("hash-a").unwrap().cache;
    let chunk = NonZeroUsize::new(2).unwrap();
    let mut again = sample_word("a");
    again.elapsed_ns = 73;
    again.facts[0].attempts = 11;
    let words = [
        sample_word("a"),
        sample_word("b"),
        again,
        sample_word("c"),
        sample_word("d"),
    ];
    for n in 0..=words.len() {
        let mut direct = open();
        if n == 0 {
            direct.flush(&sample_run(), &[]).unwrap();
        }
        for group in words[..n].chunks(chunk.get()) {
            direct.flush(&sample_run(), group).unwrap();
        }
        for capacity in [1, 4 * 1024 * 1024] {
            let mut buffer = StatsRunBuffer::with_capacity(capacity);
            for word in &words[..n] {
                buffer.write_word(word).unwrap();
            }
            let (cache, last_id) = buffer
                .seal()
                .unwrap()
                .replay(open(), &sample_run(), Some(chunk))
                .unwrap();
            assert_eq!(last_id, n.div_ceil(chunk.get()).max(1) as i64);
            assert_same_rows(&direct, &cache);
        }
    }
}

#[test]
fn staged_and_replayed_chunks_preserve_concurrent_ids_labels_and_replacements() {
    let group = NonZeroUsize::new(2).unwrap();
    for version in [schema::SCHEMA_VERSION, schema::COMPACT_SCHEMA_VERSION] {
        for prior in ["none", "before", "during"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("cache.sqlite");
            let open = || {
                StatsCache::open_with_version(&path, "hash-a", version)
                    .unwrap()
                    .cache
            };
            let mut direct = StatsCache::open_on_version(
                Connection::open_in_memory().unwrap(),
                "hash-a",
                version,
            )
            .unwrap()
            .cache;
            let mut seed = sample_word("duplicate");
            seed.facts[0].object_label = "First label".into();
            let seed_words = [sample_word("prior"), seed];
            if prior != "none" {
                direct.flush(&sample_run(), &seed_words).unwrap();
            }
            if prior == "before" {
                open().flush(&sample_run(), &seed_words).unwrap();
            }
            let mut stage =
                staged::BatchWriter::new(open(), sample_run(), Some(group), |_| Ok(())).unwrap();
            let mut large = sample_word("middle");
            large.facts[0].object_key = "large".repeat(4096);
            large.facts[0].object_label = "Spilled label".into();
            let mut replaced = sample_word("duplicate");
            replaced.work += 1;
            let words = [sample_word("duplicate"), large, replaced];
            stage.write_word(words[0].clone()).unwrap();
            assert_eq!(stage.spilled_bytes(), 0);
            stage.limit_raw_queue(1);
            stage.write_word(words[1].clone()).unwrap();
            let spill = stage.spilled_bytes();
            assert!(spill > 16 * 1024);
            stage.limit_raw_queue(1024 * 1024);
            stage.write_word(words[2].clone()).unwrap();
            assert_eq!(stage.spilled_bytes(), spill);
            if prior == "during" {
                open().flush(&sample_run(), &seed_words).unwrap();
            }
            for chunk in words.chunks(group.get()) {
                direct.flush(&sample_run(), chunk).unwrap();
            }
            let (result, _) = stage.finish().unwrap();
            assert_same_rows(&direct, &result);
        }
    }
}

#[test]
fn spill_file_is_truncated_and_offsets_reused_without_mixing_words() {
    let group = NonZeroUsize::new(2).unwrap();
    for cap in [1, 2_000] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let mut direct = StatsCache::open_on_version(
            Connection::open_in_memory().unwrap(),
            "hash-a",
            schema::SCHEMA_VERSION,
        )
        .unwrap()
        .cache;
        let open = StatsCache::open(&path, "hash-a").unwrap().cache;
        let mut stage =
            staged::BatchWriter::new(open, sample_run(), Some(group), |_| Ok(())).unwrap();
        stage.limit_raw_queue(1);
        stage.limit_spill(cap);
        let words: Vec<_> = (0..12)
            .map(|i| {
                let mut word = sample_word(&format!("w{i}"));
                word.work += i;
                word.facts[0].object_key = format!("key-{i}-{}", "x".repeat(300));
                word.facts[0].object_label = format!("Label {i}");
                word
            })
            .collect();
        let mut high_water = 0;
        for word in &words {
            stage.write_word(word.clone()).unwrap();
            high_water = high_water.max(stage.spilled_bytes());
        }
        let total: u64 = stage.spilled_bytes();
        // Truncation must have kept the file below the unbounded total.
        assert!(
            high_water < 12 * 300 && total <= high_water,
            "cap {cap}: {high_water}"
        );
        for chunk in words.chunks(group.get()) {
            direct.flush(&sample_run(), chunk).unwrap();
        }
        let (result, _) = stage.finish().unwrap();
        assert_same_rows(&direct, &result);
        let forms: Vec<String> = result
            .conn
            .prepare("SELECT form FROM word ORDER BY rowid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let expected: Vec<String> = (0..12).map(|i| format!("w{i}")).collect();
        assert_eq!(forms, expected, "cap {cap}");
    }
}

#[test]
fn final_checkpoint_waits_for_a_reader_instead_of_failing_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.sqlite");
    let mut cache = StatsCache::open_batch(
        &path,
        "hash-a",
        schema::StatsProfile::Full,
        false,
        &mut || {},
    )
    .unwrap()
    .cache;
    cache.flush(&sample_run(), &[sample_word("first")]).unwrap();
    // A snapshot older than the last commit blocks a TRUNCATE checkpoint.
    let reader = Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let before: i64 = reader
        .query_row("SELECT count(*) FROM word", [], |row| row.get(0))
        .unwrap();
    assert_eq!(before, 1);
    cache
        .flush(&sample_run(), &[sample_word("second")])
        .unwrap();
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(1500));
        reader.execute_batch("COMMIT").unwrap();
    });
    cache.checkpoint_and_close().unwrap();
    release.join().unwrap();
    let check = Connection::open(&path).unwrap();
    let words: i64 = check
        .query_row("SELECT count(*) FROM word", [], |row| row.get(0))
        .unwrap();
    assert_eq!(words, 2);
}

#[test]
fn abandoned_or_failed_staging_leaves_a_fresh_cache_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.sqlite");
    let open = || StatsCache::open(&path, "hash-a").unwrap().cache;
    for fail in [false, true] {
        let mut stage =
            staged::BatchWriter::new(open(), sample_run(), NonZeroUsize::new(1), |_| Ok(()))
                .unwrap();
        for i in 0..4 {
            stage.write_word(sample_word(&format!("w{i}"))).unwrap();
        }
        if fail {
            let mut bad = sample_word("invalid");
            bad.facts[0].attempts = u64::MAX;
            stage.write_word(bad).unwrap();
            assert!(matches!(
                stage.finish(),
                Err(StatsError::CounterOverflow { .. })
            ));
        } else {
            drop(stage);
        }
        let count: usize = open()
            .conn
            .query_row(
                "SELECT (SELECT count(*) FROM run) + (SELECT count(*) FROM word)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[test]
fn failed_bulk_copy_rolls_back_every_table_and_engine_claim() {
    for table in ["word", "gate_fact"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite");
        let open = || StatsCache::open(&path, "hash-a").unwrap().cache;
        let cache = open();
        cache
            .conn
            .execute_batch(&format!("CREATE UNIQUE INDEX reject_copy ON {table} ((1))"))
            .unwrap();
        let mut batch =
            staged::BatchWriter::new(cache, sample_run(), NonZeroUsize::new(1), |_| Ok(()))
                .unwrap();
        for form in ["a", "b"] {
            let mut word = sample_word(form);
            word.gates = Some(vec![GateRecord {
                object_key: "entry-a".into(),
                object_kind: ObjectKind::LexEntry,
                object_label: "Entry A".into(),
                identity_quality: IdentityQuality::Authored,
                morpheme: Some(StructuralLocator::new("morph-a", "Morpheme A")),
                feature_key: "f".into(),
                feature_kind: "k".into(),
                feature_label: "F".into(),
                mode: "required".into(),
                passed: 1,
                blocked: 2,
            }]);
            batch.write_word(word).unwrap();
        }
        let Err(StatsError::Sqlite(error)) = batch.finish() else {
            panic!("expected a constraint failure copying {table}");
        };
        assert!(error.to_string().contains("reject_copy"), "{error}");
        let reopened = open();
        assert_same_rows(
            &StatsCache::open_in_memory("hash-a").unwrap().cache,
            &reopened,
        );
        let integrity: String = reopened
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
    }
}

#[test]
fn multi_row_inserts_preserve_duplicate_fact_replacement_and_gate_sums() {
    let mut cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    let mut word = sample_word("w");
    let fact = word.facts[0].clone();
    let gate = GateRecord {
        object_key: fact.object_key.clone(),
        object_label: fact.object_label.clone(),
        object_kind: fact.object_kind,
        identity_quality: fact.identity_quality,
        morpheme: None,
        feature_key: "f".into(),
        feature_kind: "k".into(),
        feature_label: "F".into(),
        mode: "required".into(),
        passed: 2,
        blocked: 1,
    };
    word.facts = (0..INSERT_ROWS + 1)
        .map(|i| FactRecord {
            attempts: i as u64,
            ..fact.clone()
        })
        .collect();
    word.gates = Some(vec![gate; word.facts.len()]);
    cache.flush(&sample_run(), &[word]).unwrap();
    let values: (usize, usize, usize) = cache
        .connection()
        .query_row(
            "SELECT attempts, passed, blocked FROM fact JOIN gate_fact USING(word_id, object_id)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        values,
        (INSERT_ROWS, 2 * (INSERT_ROWS + 1), INSERT_ROWS + 1)
    );
}

#[test]
fn buffered_run_replays_oversized_and_escaped_records_in_order() {
    let open = || {
        StatsCache::open_on_version(
            Connection::open_in_memory().unwrap(),
            "hash-a",
            schema::SCHEMA_VERSION,
        )
        .unwrap()
        .cache
    };
    let mut large = sample_word("large");
    large.facts[0].object_key = "large-rule".into();
    large.facts[0].object_label = "escaped \"label\"\nβ\t".repeat(70_000);
    let words = [sample_word("before"), large, sample_word("after\nβ")];
    let mut direct = open();
    direct.flush(&sample_run(), &words).unwrap();

    let mut buffer = StatsRunBuffer::with_capacity(1);
    for word in &words {
        buffer.write_word(word).unwrap();
    }
    let (buffered, _) = buffer.flush(open(), &sample_run()).unwrap();
    assert_same_rows(&direct, &buffered);
}

#[test]
fn buffered_runs_discard_abandoned_poisoned_and_rejected_observations() {
    let dir = TempDir::new("stats-buffer-rollback");
    let path = dir.path().join("stats.sqlite");
    for capacity in [1, 4 * 1024 * 1024] {
        let mut cache = StatsCache::open(&path, "hash-a").unwrap().cache;
        cache.flush(&sample_run(), &[sample_word("apu")]).unwrap();
        let before = cache
            .connection()
            .query_row("SELECT COUNT(*) FROM run", [], |r| r.get::<_, u64>(0))
            .unwrap();
        let mut replacement = sample_word("apu");
        replacement.passes = 99;
        for failure in [
            "abandon",
            "poison",
            "seal",
            "record",
            "elapsed",
            "decode",
            "truncated string",
            "missing word",
        ] {
            let mut buffer = StatsRunBuffer::with_capacity(capacity);
            buffer.write_word(&replacement).unwrap();
            match failure {
                "abandon" => {
                    drop(buffer);
                }
                "poison" | "seal" => {
                    buffer.records = Some(
                        StatsRunBuffer::encode_spool(tempfile::spooled_tempfile_in(
                            1,
                            dir.path().join("missing"),
                        ))
                        .unwrap(),
                    );
                    let mut big = replacement.clone();
                    if failure == "seal" {
                        buffer.write_word(&big).unwrap();
                        assert!(matches!(
                            buffer.flush(cache, &sample_run()),
                            Err(StatsError::Io(_))
                        ));
                    } else {
                        // Incompressible input forces a write to the missing directory before sealing.
                        let mut state = 1_u32;
                        big.form = (0..2 * 1024 * 1024)
                            .map(|_| {
                                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                                char::from(32 + (state >> 26) as u8)
                            })
                            .collect();
                        assert!(buffer.write_word(&big).is_err());
                        assert!(matches!(
                            buffer.write_word(&replacement),
                            Err(StatsError::RunWriteFailed)
                        ));
                        assert!(matches!(
                            buffer.flush(cache, &sample_run()),
                            Err(StatsError::RunWriteFailed)
                        ));
                    }
                }
                "record" => {
                    let mut bad = sample_word("apa");
                    bad.facts[0].attempts = u64::MAX;
                    buffer.write_word(&bad).unwrap();
                    assert!(matches!(
                        buffer.flush(cache, &sample_run()),
                        Err(StatsError::CounterOverflow { .. })
                    ));
                }
                "elapsed" => {
                    let mut bad = sample_word("apa");
                    bad.elapsed_ns = i64::MAX as u64;
                    buffer.write_word(&bad).unwrap();
                    assert!(matches!(
                        buffer.flush(cache, &sample_run()),
                        Err(StatsError::CounterOverflow {
                            counter: "total_elapsed_ns",
                            ..
                        })
                    ));
                }
                "missing word" => {
                    let mut shortened = StatsRunBuffer::with_capacity(capacity);
                    shortened.write_word(&replacement).unwrap();
                    buffer.write_word(&replacement).unwrap();
                    buffer.records = shortened.records;
                    assert!(matches!(
                        buffer.flush(cache, &sample_run()),
                        Err(StatsError::Io(_))
                    ));
                }
                "decode" | "truncated string" => {
                    if failure == "decode" {
                        buffer.encoder().unwrap().write_all(&[1, 0xff]).unwrap();
                    } else {
                        (2_u64 << 20).encode(buffer.encoder().unwrap()).unwrap();
                        buffer.encoder().unwrap().write_all(&[0; 64]).unwrap();
                    }
                    assert!(matches!(
                        buffer.flush(cache, &sample_run()),
                        Err(StatsError::Io(_))
                    ));
                }
                _ => unreachable!(),
            }
            cache = StatsCache::open(&path, "hash-a").unwrap().cache;
            let passes: u64 = cache
                .connection()
                .query_row("SELECT passes FROM word WHERE form = 'apu'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            let runs: u64 = cache
                .connection()
                .query_row("SELECT COUNT(*) FROM run", [], |r| r.get(0))
                .unwrap();
            let words: u64 = cache
                .connection()
                .query_row("SELECT COUNT(*) FROM word", [], |r| r.get(0))
                .unwrap();
            assert_eq!(passes, 1, "{failure}");
            assert_eq!(runs, before, "{failure}");
            assert_eq!(words, 1, "{failure}");
        }
    }
}

#[test]
fn dropped_and_failed_streamed_runs_roll_back_without_replacing_prior_words() {
    let dir = TempDir::new("stats-stream-rollback");
    let path = dir.path().join("stats.sqlite");
    for fail in [false, true] {
        let mut cache = StatsCache::open(&path, "hash-a").unwrap().cache;
        cache.flush(&sample_run(), &[sample_word("apu")]).unwrap();
        let mut writer = cache.into_run(&sample_run()).unwrap();
        let mut replacement = sample_word("apu");
        replacement.passes = 99;
        writer.write_word(&replacement).unwrap();
        if fail {
            replacement.facts[0].attempts = u64::MAX;
            assert!(writer.write_word(&replacement).is_err());
            assert!(matches!(
                writer.write_word(&sample_word("apa")),
                Err(StatsError::RunWriteFailed)
            ));
            assert!(matches!(writer.finish(), Err(StatsError::RunWriteFailed)));
        } else {
            drop(writer);
        }
        let restored = StatsCache::open(&path, "hash-a").unwrap().cache;
        let passes: u64 = restored
            .connection()
            .query_row("SELECT passes FROM word WHERE form = 'apu'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(passes, 1);
        let runs: u64 = restored
            .connection()
            .query_row("SELECT COUNT(*) FROM run", [], |r| r.get(0))
            .unwrap();
        assert_eq!(runs, if fail { 2 } else { 1 });
    }
}

#[test]
fn streamed_run_refuses_invalid_identity_and_elapsed_overflow() {
    let cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    let mut run = sample_run();
    run.grammar_hash = "other".into();
    assert!(matches!(
        cache.into_run(&run),
        Err(StatsError::GrammarMismatch { .. })
    ));
    let cache = StatsCache::open_in_memory("hash-a").unwrap().cache;
    let mut writer = cache.into_run(&sample_run()).unwrap();
    let mut word = sample_word("apu");
    word.elapsed_ns = i64::MAX as u64;
    writer.write_word(&word).unwrap();
    word.form = "beta".into();
    word.elapsed_ns = 1;
    assert!(matches!(
        writer.write_word(&word),
        Err(StatsError::CounterOverflow {
            counter: "total_elapsed_ns",
            ..
        })
    ));
    assert!(matches!(writer.finish(), Err(StatsError::RunWriteFailed)));
}
