//! `PGMLM1` v1 binary exporter for collapsed `C43` models (`F32` or symmetric per-row `I8PerRow` clamped to `[-127, 127]` via `pg_morphlm::gemm::quantize_row_i8`).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const MAX_TMP_STEM_BYTES: usize = 180;

use pg_morphlm::format::{
    Archive, FormatError, TensorData, TensorRecord, MAX_TENSORS, MAX_WEIGHT_BYTES,
};
use pg_morphlm::gemm::quantize_row_i8;

use super::collapse::{CollapseError, CollapsedTargetModel};

/// Storage dtype for 2D weight matrices in exported `PGMLM1` v1 bytes (1D tensors always stay `F32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgMlm1Dtype {
    F32,
    I8PerRow,
}

/// Caller-supplied stamps and dtype options for `PGMLM1` v1 export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PgMlm1ExportOptions {
    pub dtype: PgMlm1Dtype,
    pub grammar_hash: [u8; 32],
    pub vocab_hash: [u8; 32],
}

impl PgMlm1ExportOptions {
    pub fn new(dtype: PgMlm1Dtype, grammar_hash: [u8; 32], vocab_hash: [u8; 32]) -> Self {
        Self {
            dtype,
            grammar_hash,
            vocab_hash,
        }
    }
}

/// Build a validated `pg_morphlm::Archive` from a [`CollapsedTargetModel`].
pub fn build_pgmlm1_archive(
    model: &CollapsedTargetModel,
    opts: &PgMlm1ExportOptions,
) -> Result<Archive, CollapseError> {
    model.config.validate()?;
    if model.tensors.len() > MAX_TENSORS {
        return Err(CollapseError::PgMlm1(FormatError::InvalidConfig(format!(
            "n_tensors={} exceeds {MAX_TENSORS}",
            model.tensors.len()
        ))));
    }

    let mut tensors = BTreeMap::new();
    let mut total_weight_bytes = 0usize;

    for (name, t) in &model.tensors {
        let total = t
            .rows
            .checked_mul(t.cols)
            .ok_or_else(|| CollapseError::PgMlm1(FormatError::InvalidShape(name.clone())))?;
        if t.data.len() != total {
            return Err(CollapseError::PgMlm1(FormatError::InvalidShape(format!(
                "{name}: data length {} != rows*cols ({total})",
                t.data.len()
            ))));
        }
        if let Some(index) = t.data.iter().position(|v| !v.is_finite()) {
            return Err(CollapseError::NonFiniteFloat {
                name: name.clone(),
                index,
            });
        }
        if t.ndim != 1 && t.ndim != 2 {
            return Err(CollapseError::PgMlm1(FormatError::InvalidNdim(t.ndim)));
        }
        if t.ndim == 1 && t.cols != 1 {
            return Err(CollapseError::PgMlm1(FormatError::InvalidShape(format!(
                "{name}: 1D tensor has cols={}",
                t.cols
            ))));
        }

        let (payload_bytes, data) = match (t.ndim, opts.dtype) {
            (1, _) | (2, PgMlm1Dtype::F32) => {
                let bytes = total.checked_mul(4).ok_or_else(|| {
                    CollapseError::PgMlm1(FormatError::InvalidShape(name.clone()))
                })?;
                (bytes, TensorData::F32(t.data.clone()))
            }
            (2, PgMlm1Dtype::I8PerRow) => {
                let (scales, q) = quantize_matrix_per_row_i8(t.rows, t.cols, &t.data);
                let scale_bytes = t.rows.checked_mul(4).ok_or_else(|| {
                    CollapseError::PgMlm1(FormatError::InvalidShape(name.clone()))
                })?;
                let bytes = scale_bytes.checked_add(total).ok_or_else(|| {
                    CollapseError::PgMlm1(FormatError::InvalidShape(name.clone()))
                })?;
                (bytes, TensorData::I8PerRow { scales, data: q })
            }
            _ => return Err(CollapseError::PgMlm1(FormatError::InvalidNdim(t.ndim))),
        };

        total_weight_bytes = total_weight_bytes
            .checked_add(payload_bytes)
            .ok_or_else(|| {
                CollapseError::PgMlm1(FormatError::InvalidConfig(format!(
                    "weight payload overflow at {name}"
                )))
            })?;
        if total_weight_bytes > MAX_WEIGHT_BYTES {
            return Err(CollapseError::PgMlm1(FormatError::InvalidConfig(format!(
                "weight payload {total_weight_bytes} bytes exceeds {MAX_WEIGHT_BYTES}"
            ))));
        }

        tensors.insert(
            name.clone(),
            TensorRecord {
                ndim: t.ndim,
                rows: t.rows,
                cols: t.cols,
                data,
            },
        );
    }

    Ok(Archive {
        config: model.config.clone(),
        grammar_hash: opts.grammar_hash,
        vocab_hash: opts.vocab_hash,
        tensors,
    })
}

/// Serialize a [`CollapsedTargetModel`] into validated `PGMLM1` v1 wire bytes.
pub fn export_pgmlm1_bytes(
    model: &CollapsedTargetModel,
    opts: &PgMlm1ExportOptions,
) -> Result<Vec<u8>, CollapseError> {
    let archive = build_pgmlm1_archive(model, opts)?;
    let bytes = archive.to_bytes()?;
    // Round-trip header/tensor framing sanity check via the authoritative consumer parser.
    let parsed = Archive::from_bytes(&bytes)?;
    if parsed.grammar_hash != opts.grammar_hash {
        return Err(CollapseError::PgMlm1(FormatError::StampMismatch {
            field: "grammar_hash",
            expected: opts.grammar_hash,
            got: parsed.grammar_hash,
        }));
    }
    if parsed.vocab_hash != opts.vocab_hash {
        return Err(CollapseError::PgMlm1(FormatError::StampMismatch {
            field: "vocab_hash",
            expected: opts.vocab_hash,
            got: parsed.vocab_hash,
        }));
    }
    Ok(bytes)
}

/// Atomically serialize a [`CollapsedTargetModel`] to a `PGMLM1` v1 file on disk.
pub fn export_pgmlm1_file(
    model: &CollapsedTargetModel,
    path: impl AsRef<Path>,
    opts: &PgMlm1ExportOptions,
) -> Result<usize, CollapseError> {
    let path = path.as_ref();
    let bytes = export_pgmlm1_bytes(model, opts)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| CollapseError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
    }
    let raw_stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pgmlm1");
    let stem = truncate_utf8(raw_stem, MAX_TMP_STEM_BYTES);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{stem}.{}.{seq}.tmp", std::process::id());
    let tmp_path = path.with_file_name(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if let Err(source) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(CollapseError::Io {
            path: path.display().to_string(),
            source,
        });
    }
    Ok(bytes.len())
}

/// Symmetric per-row `f32 -> i8` quantization clamped to `[-127, 127]`, unpadded.
fn quantize_matrix_per_row_i8(rows: usize, cols: usize, data: &[f32]) -> (Vec<f32>, Vec<i8>) {
    let mut scales = Vec::with_capacity(rows);
    let mut out = vec![0i8; rows * cols];
    for r in 0..rows {
        let src = &data[r * cols..(r + 1) * cols];
        let dst = &mut out[r * cols..(r + 1) * cols];
        scales.push(quantize_row_i8(src, dst));
    }
    (scales, out)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
