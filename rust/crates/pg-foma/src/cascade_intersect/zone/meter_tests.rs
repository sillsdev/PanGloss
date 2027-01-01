use super::*;

fn chain_skel(n: usize) -> Skel {
    let mut sk = Skel::default();
    for _ in 0..n {
        sk.state(false);
    }
    sk.finals[n - 1] = true;
    for i in 0..n - 1 {
        sk.eps.push((i, i + 1));
    }
    sk
}

fn nh_pos(lex: NhLexicon) -> Position {
    let alt = Alt {
        rule: MRuleId(0),
        redup: None,
        allomorph: 0,
        pre: Vec::new(),
        suf: Vec::new(),
        nonhead: Some(NhBlock {
            prefix: false,
            before: Vec::new(),
            after: Vec::new(),
            lexicon: std::sync::Arc::new(lex),
            affixed: None,
        }),
    };
    Position::new(1, vec![alt])
}

#[test]
fn emit_refuses_when_closures_exceed_byte_limit() {
    let n = 200;
    let sk = chain_skel(n);
    let header = (n as u64) * 3 * VEC_HEADER_BYTES + (sk.eps.len() as u64) * INDEX_BYTES;
    let mut meter = BuildMeter::new(header + 16 * INDEX_BYTES, u64::MAX);
    let mut b = NfaBuilder::new("emit-bytes", 2, &mut meter);
    let err = emit(sk, 0, &mut b).unwrap_err();
    assert_eq!(err.dim, BuildStop::BuildBytes);
    assert_eq!(err.what, "zone emit closures");
}

#[test]
fn emit_refuses_when_closures_exceed_step_limit() {
    let sk = chain_skel(200);
    let mut meter = BuildMeter::new(u64::MAX, 50);
    let mut b = NfaBuilder::new("emit-steps", 2, &mut meter);
    let err = emit(sk, 0, &mut b).unwrap_err();
    assert_eq!(err.dim, BuildStop::BuildSteps);
    assert_eq!(err.what, "zone emit closures");
}

#[test]
fn nh_block_refuses_when_meter_cannot_cover_trie_copy() {
    let lex: NhLexicon = (0..100u32)
        .map(|i| (i, (0..10u32).map(|k| (i + k) % 4).collect()))
        .collect();
    let pos = nh_pos(lex);
    let mut tight = BuildMeter::new(4_096, u64::MAX);
    let err = match build_zone(
        "nh-budget",
        4,
        &[],
        ZoneKind::Pool,
        std::slice::from_ref(&pos),
        &mut tight,
    ) {
        Err(e) => e,
        Ok(_) => panic!("expected tight meter refusal"),
    };
    assert_eq!(err.dim, BuildStop::BuildBytes);
    assert_eq!(err.what, "compounding non-head trie copies");

    let mut roomy = BuildMeter::default_limits();
    assert!(build_zone("nh-budget", 4, &[], ZoneKind::Pool, &[pos], &mut roomy).is_ok());
    assert!(roomy.bytes() > 0);
}

#[test]
fn nh_block_refuses_when_many_empty_entries_exceed_meter() {
    let lex: NhLexicon = (0..200u32).map(|i| (i, Vec::new())).collect();
    let pos = nh_pos(lex);
    let mut tight = BuildMeter::new(4_096, u64::MAX);
    let err = match build_zone(
        "nh-empty-budget",
        4,
        &[],
        ZoneKind::Pool,
        std::slice::from_ref(&pos),
        &mut tight,
    ) {
        Err(e) => e,
        Ok(_) => panic!("expected tight meter refusal"),
    };
    assert_eq!(err.dim, BuildStop::BuildBytes);
    assert_eq!(err.what, "compounding non-head trie copies");

    let mut roomy = BuildMeter::default_limits();
    assert!(build_zone(
        "nh-empty-budget",
        4,
        &[],
        ZoneKind::Pool,
        &[pos],
        &mut roomy
    )
    .is_ok());
}
