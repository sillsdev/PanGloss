//! Real trained Stage-3 `C43` checkpoint parity & latency test (env-driven, `#[ignore]`).

use std::env;
use std::fs;
use std::time::Instant;

use pg_morphlm::{Backend, MorphLm, Precision, ReadingInput, Workspace};

fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += (x as f64) * (y as f64);
        na += (x as f64) * (x as f64);
        nb += (y as f64) * (y as f64);
    }
    (dot / (na.sqrt() * nb.sqrt() + 1e-12)) as f32
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| (x - y).abs())
        .fold(0.0f32, f32::max)
}

fn log_softmax_at(logits: &[f32], idx: usize) -> f32 {
    let m = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let lse = logits.iter().map(|&v| (v - m).exp()).sum::<f32>().ln() + m;
    logits[idx] - lse
}

fn neg_bce_with_logits(logit: f32, target: f32) -> f32 {
    let max_val = logit.max(0.0);
    -(max_val - logit * target + (-logit.abs()).exp().ln_1p())
}

fn argmax(xs: &[f32]) -> usize {
    xs.iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

struct OwnedReading {
    root_id: usize,
    pos_id: usize,
    root_pos_id: usize,
    weight: f32,
    affixes: Vec<(usize, usize, usize)>,
}

struct Candidate {
    pos_id: usize,
    root_id: usize,
    ref_score: f32,
    excl_vals: Vec<i32>,
    rep_bits: Vec<f32>,
}

struct Cases {
    seq_len: usize,
    d_model: usize,
    n_pos: usize,
    n_roots: usize,
    n_excl_logits: usize,
    n_rep: usize,
    masked: Vec<bool>,
    tokens: Vec<Vec<OwnedReading>>,
    force_pos: Vec<usize>,
    force_root: Vec<usize>,
    cand_t: usize,
    excl_slices: Vec<(usize, usize)>,
    cands: Vec<Candidate>,
}

fn parse_cases(text: &str) -> Cases {
    let mut lines = text.lines();
    let hdr: Vec<usize> = lines
        .next()
        .expect("header")
        .split_whitespace()
        .map(|s| s.parse().expect("u"))
        .collect();
    let (seq_len, d_model, n_pos, n_roots, n_excl_logits, n_rep) =
        (hdr[0], hdr[1], hdr[2], hdr[3], hdr[4], hdr[5]);

    let mut masked = Vec::with_capacity(seq_len);
    let mut tokens = Vec::with_capacity(seq_len);
    for _ in 0..seq_len {
        let th: Vec<usize> = lines
            .next()
            .expect("tok header")
            .split_whitespace()
            .map(|s| s.parse().expect("u"))
            .collect();
        masked.push(th[0] != 0);
        let mut rds = Vec::with_capacity(th[1]);
        for _ in 0..th[1] {
            let parts: Vec<&str> = lines.next().expect("reading").split_whitespace().collect();
            let root_id: usize = parts[0].parse().expect("r");
            let pos_id: usize = parts[1].parse().expect("p");
            let root_pos_id: usize = parts[2].parse().expect("rp");
            let weight: f32 = parts[3].parse().expect("w");
            let n_aff: usize = parts[4].parse().expect("na");
            let mut affixes = Vec::with_capacity(n_aff);
            for a in 0..n_aff {
                let b = 5 + a * 3;
                affixes.push((
                    parts[b].parse().expect("m"),
                    parts[b + 1].parse().expect("s"),
                    parts[b + 2].parse().expect("o"),
                ));
            }
            rds.push(OwnedReading {
                root_id,
                pos_id,
                root_pos_id,
                weight,
                affixes,
            });
        }
        tokens.push(rds);
    }

    let force_pos: Vec<usize> = lines
        .next()
        .expect("force_pos")
        .split_whitespace()
        .map(|s| s.parse().expect("fp"))
        .collect();
    let force_root: Vec<usize> = lines
        .next()
        .expect("force_root")
        .split_whitespace()
        .map(|s| s.parse().expect("fr"))
        .collect();
    let ch: Vec<usize> = lines
        .next()
        .expect("cand header")
        .split_whitespace()
        .map(|s| s.parse().expect("u"))
        .collect();
    let (cand_t, n_cands, n_excl) = (ch[0], ch[1], ch[2]);
    let sl_vals: Vec<usize> = lines
        .next()
        .expect("excl_slices")
        .split_whitespace()
        .map(|s| s.parse().expect("u"))
        .collect();
    let excl_slices: Vec<(usize, usize)> = (0..n_excl)
        .map(|i| (sl_vals[2 * i], sl_vals[2 * i + 1]))
        .collect();

    let mut cands = Vec::with_capacity(n_cands);
    for _ in 0..n_cands {
        let line = lines.next().expect("cand line");
        let (lhs, rhs) = line.split_once('|').expect("pipe");
        let lp: Vec<&str> = lhs.split_whitespace().collect();
        let pos_id: usize = lp[0].parse().expect("cp");
        let root_id: usize = lp[1].parse().expect("cr");
        let ref_score: f32 = lp[2].parse().expect("cs");
        let excl_vals: Vec<i32> = lp[3..].iter().map(|s| s.parse().expect("ev")).collect();
        let rep_bits: Vec<f32> = rhs
            .split_whitespace()
            .map(|s| s.parse::<f32>().expect("rb"))
            .collect();
        cands.push(Candidate {
            pos_id,
            root_id,
            ref_score,
            excl_vals,
            rep_bits,
        });
    }

    Cases {
        seq_len,
        d_model,
        n_pos,
        n_roots,
        n_excl_logits,
        n_rep,
        masked,
        tokens,
        force_pos,
        force_root,
        cand_t,
        excl_slices,
        cands,
    }
}

fn score_candidates(
    model: &MorphLm,
    h_row: &[f32],
    excl_slices: &[(usize, usize)],
    cands: &[Candidate],
    backend: Backend,
) -> Vec<f32> {
    let mut cfg1 = model.config.clone();
    cfg1.max_seq_len = 1;
    let mut ws = Workspace::new(&cfg1);
    let d = model.config.d_model;
    let mut scores = Vec::with_capacity(cands.len());
    for c in cands {
        ws.x[..d].copy_from_slice(h_row);
        model.forward_head(1, Some(&[c.pos_id]), Some(&[c.root_id]), &mut ws, backend);
        let mut s = log_softmax_at(&ws.pos_logits[..model.config.n_pos], c.pos_id)
            + log_softmax_at(&ws.root_logits[..model.config.n_roots], c.root_id);
        for (&(a, b), &ev) in excl_slices.iter().zip(&c.excl_vals) {
            if ev >= 0 {
                s += log_softmax_at(&ws.excl_logits[a..b], ev as usize);
            }
        }
        for (j, &bit) in c.rep_bits.iter().enumerate() {
            s += neg_bce_with_logits(ws.rep_logits[j], bit);
        }
        scores.push(s);
    }
    scores
}

fn spearman_or_pairwise(a: &[f32], b: &[f32]) -> (usize, usize) {
    let mut agree = 0usize;
    let mut total = 0usize;
    for i in 0..a.len() {
        for j in (i + 1)..a.len() {
            if (a[i] - a[j]).abs() > 1e-6 {
                total += 1;
                if (a[i] > a[j]) == (b[i] > b[j]) {
                    agree += 1;
                }
            }
        }
    }
    (agree, total)
}

#[test]
#[ignore = "requires exported Stage-3 C43 checkpoint fixtures; runner: cargo test -p pg-morphlm --release --test c43_real_parity -- --ignored --nocapture"]
fn real_c43_checkpoint_parity() {
    let f32_path = env::var("PG_MORPHLM_C43_F32").expect("PG_MORPHLM_C43_F32");
    let i8_path = env::var("PG_MORPHLM_C43_I8").expect("PG_MORPHLM_C43_I8");
    let cases_path = env::var("PG_MORPHLM_C43_CASES").expect("PG_MORPHLM_C43_CASES");
    let ref_path = env::var("PG_MORPHLM_C43_REF").expect("PG_MORPHLM_C43_REF");

    let f32_bytes = fs::read(&f32_path).expect("read f32 pgmlm");
    let i8_bytes = fs::read(&i8_path).expect("read i8 pgmlm");
    let cases_text = fs::read_to_string(&cases_path).expect("read cases");
    let ref_bytes = fs::read(&ref_path).expect("read ref");

    let m_f32 = MorphLm::from_bytes_with_precision(&f32_bytes, Precision::F32).expect("load f32");
    let m_i8 = MorphLm::from_bytes_with_precision(&i8_bytes, Precision::I8).expect("load i8");
    let cases = parse_cases(&cases_text);

    let ref_f32: Vec<f32> = ref_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect();
    let t = cases.seq_len;
    let n_h = t * cases.d_model;
    let n_p = t * cases.n_pos;
    let n_r = t * cases.n_roots;
    let n_e = t * cases.n_excl_logits;
    let n_rp = t * cases.n_rep;

    let mut off = 0usize;
    let ref_h = &ref_f32[off..off + n_h];
    off += n_h;
    let ref_pos = &ref_f32[off..off + n_p];
    off += n_p;
    let ref_root = &ref_f32[off..off + n_r];
    off += n_r;
    let ref_excl = &ref_f32[off..off + n_e];
    off += n_e;
    let ref_rep = &ref_f32[off..off + n_rp];
    off += n_rp;
    assert_eq!(off, ref_f32.len());

    let tok_vecs: Vec<Vec<ReadingInput<'_>>> = cases
        .tokens
        .iter()
        .map(|rds| {
            rds.iter()
                .map(|r| ReadingInput {
                    root_id: r.root_id,
                    pos_id: r.pos_id,
                    root_pos_id: r.root_pos_id,
                    affixes: &r.affixes,
                    weight: r.weight,
                })
                .collect()
        })
        .collect();
    let seq: Vec<&[ReadingInput<'_>]> = tok_vecs.iter().map(Vec::as_slice).collect();

    let mut ws_f32 = Workspace::new(&m_f32.config);
    let mut ws_i8 = Workspace::new(&m_i8.config);
    let mut ws_i8_sc = Workspace::new(&m_i8.config);

    m_f32.forward_readings_full(
        &seq,
        &cases.masked,
        Some(&cases.force_pos),
        Some(&cases.force_root),
        &mut ws_f32,
        Backend::Scalar,
    );
    m_i8.forward_readings_full(
        &seq,
        &cases.masked,
        Some(&cases.force_pos),
        Some(&cases.force_root),
        &mut ws_i8,
        Backend::Auto,
    );
    m_i8.forward_readings_full(
        &seq,
        &cases.masked,
        Some(&cases.force_pos),
        Some(&cases.force_root),
        &mut ws_i8_sc,
        Backend::Scalar,
    );
    let h_cos = cosine_sim(&ws_i8.x[..n_h], &ws_i8_sc.x[..n_h]);
    let h_diff = max_abs_diff(&ws_i8.x[..n_h], &ws_i8_sc.x[..n_h]);
    assert!(
        h_cos >= 0.999999 && h_diff < 1e-2,
        "scalar vs auto h_final mismatch (cos={h_cos}, max_diff={h_diff})"
    );
    let r_cos = cosine_sim(&ws_i8.root_logits[..n_r], &ws_i8_sc.root_logits[..n_r]);
    let r_diff = max_abs_diff(&ws_i8.root_logits[..n_r], &ws_i8_sc.root_logits[..n_r]);
    assert!(
        r_cos >= 0.999999 && r_diff < 1e-2,
        "scalar vs auto root_logits mismatch (cos={r_cos}, max_diff={r_diff})"
    );

    let cos_h_f32 = cosine_sim(&ws_f32.x[..n_h], ref_h);
    let cos_p_f32 = cosine_sim(&ws_f32.pos_logits[..n_p], ref_pos);
    let cos_r_f32 = cosine_sim(&ws_f32.root_logits[..n_r], ref_root);
    let cos_e_f32 = cosine_sim(&ws_f32.excl_logits[..n_e], ref_excl);
    let cos_rp_f32 = cosine_sim(&ws_f32.rep_logits[..n_rp], ref_rep);

    let cos_h_i8 = cosine_sim(&ws_i8.x[..n_h], ref_h);
    let cos_p_i8 = cosine_sim(&ws_i8.pos_logits[..n_p], ref_pos);
    let cos_r_i8 = cosine_sim(&ws_i8.root_logits[..n_r], ref_root);
    let cos_e_i8 = cosine_sim(&ws_i8.excl_logits[..n_e], ref_excl);
    let cos_rp_i8 = cosine_sim(&ws_i8.rep_logits[..n_rp], ref_rep);

    let mut pos_agree = 0usize;
    let mut root_agree = 0usize;
    for i in 0..t {
        if argmax(&ws_i8.pos_logits[i * cases.n_pos..(i + 1) * cases.n_pos]) == cases.force_pos[i] {
            pos_agree += 1;
        }
        if argmax(&ws_i8.root_logits[i * cases.n_roots..(i + 1) * cases.n_roots])
            == cases.force_root[i]
        {
            root_agree += 1;
        }
    }

    let ref_scores: Vec<f32> = cases.cands.iter().map(|c| c.ref_score).collect();
    let ht_f32 = &ws_f32.x[cases.cand_t * cases.d_model..(cases.cand_t + 1) * cases.d_model];
    let ht_i8 = &ws_i8.x[cases.cand_t * cases.d_model..(cases.cand_t + 1) * cases.d_model];
    let scores_f32 = score_candidates(
        &m_f32,
        ht_f32,
        &cases.excl_slices,
        &cases.cands,
        Backend::Scalar,
    );
    let scores_i8 = score_candidates(
        &m_i8,
        ht_i8,
        &cases.excl_slices,
        &cases.cands,
        Backend::Auto,
    );
    let (pair_ok_i8, pair_tot) = spearman_or_pairwise(&ref_scores, &scores_i8);
    let top1_cand_ok = argmax(&ref_scores) == argmax(&scores_i8);

    // Benchmark AVX2 Auto latency over 50 runs (after 5 warmup).
    for _ in 0..5 {
        m_i8.forward_readings_full(&seq, &cases.masked, None, None, &mut ws_i8, Backend::Auto);
    }
    let iters = 50usize;
    let t0 = Instant::now();
    for _ in 0..iters {
        m_i8.forward_readings_full(&seq, &cases.masked, None, None, &mut ws_i8, Backend::Auto);
    }
    let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / (iters as f64);

    println!("=== Real C43 Parity ({i8_path}) ===");
    println!(
        "  backend={}  size_f32={:.3} MB  size_i8={:.3} MB ({:.3} MiB)",
        Backend::Auto.name(),
        f32_bytes.len() as f64 / 1e6,
        i8_bytes.len() as f64 / 1e6,
        i8_bytes.len() as f64 / (1024.0 * 1024.0)
    );
    println!(
        "  F32 vs PT: cos_h={cos_h_f32:.7} max_h={:.2e}  cos_pos={cos_p_f32:.7}  cos_root={cos_r_f32:.7}  cos_excl={cos_e_f32:.7}  cos_rep={cos_rp_f32:.7}",
        max_abs_diff(&ws_f32.x[..n_h], ref_h)
    );
    println!(
        "  F32 cand : cos={:.7} max_diff={:.2e}",
        cosine_sim(&scores_f32, &ref_scores),
        max_abs_diff(&scores_f32, &ref_scores)
    );
    println!(
        "  I8  vs PT: cos_h={cos_h_i8:.6} max_h={:.3e}  cos_pos={cos_p_i8:.6}  cos_root={cos_r_i8:.6}  cos_excl={cos_e_i8:.6}  cos_rep={cos_rp_i8:.6}",
        max_abs_diff(&ws_i8.x[..n_h], ref_h)
    );
    println!(
        "  I8  agree: pos={pos_agree}/{t}  root={root_agree}/{t}  cand_pairwise={pair_ok_i8}/{pair_tot}  cand_top1={top1_cand_ok}"
    );
    println!(
        "  I8  cand : cos={:.6} max_diff={:.3e}",
        cosine_sim(&scores_i8, &ref_scores),
        max_abs_diff(&scores_i8, &ref_scores)
    );
    println!(
        "  Latency  : {avg_ms:.3} ms/call (T={t}, full backbone+head, {})",
        Backend::Auto.name()
    );

    assert!(cos_h_f32 >= 0.99999, "F32 h cos too low: {cos_h_f32}");
    assert!(cos_p_f32 >= 0.99999, "F32 pos cos too low: {cos_p_f32}");
    assert!(cos_r_f32 >= 0.99999, "F32 root cos too low: {cos_r_f32}");
    assert!(cos_e_f32 >= 0.99999, "F32 excl cos too low: {cos_e_f32}");
    assert!(cos_rp_f32 >= 0.99999, "F32 rep cos too low: {cos_rp_f32}");
    assert!(cosine_sim(&scores_f32, &ref_scores) >= 0.99999);
    assert!(cos_h_i8 >= 0.99, "I8 h cos too low: {cos_h_i8}");
    assert!(cos_r_i8 >= 0.99, "I8 root cos too low: {cos_r_i8}");
}
