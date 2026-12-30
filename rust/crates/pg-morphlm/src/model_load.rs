//! Archive tensor extraction, finiteness checks, and weight-budget guards for `model`.

use crate::format::{Archive, FormatError, TensorData, TensorRecord, MAX_WEIGHT_BYTES};
use crate::gemm::PackedI8Matrix;

use super::{CondPos, Linear, Precision};

fn check_finite_slice(vals: &[f32], name: &str, field: &str) -> Result<(), FormatError> {
    for (idx, &v) in vals.iter().enumerate() {
        if !v.is_finite() {
            return Err(FormatError::NonFiniteFloat(format!(
                "{name} ({field}[{idx}])"
            )));
        }
    }
    Ok(())
}

pub(super) fn check_runtime_weight_bytes(
    arch: &Archive,
    precision: Precision,
) -> Result<(), FormatError> {
    let mut total_bytes = 0usize;
    for (name, rec) in &arch.tensors {
        let total = rec
            .rows
            .checked_mul(rec.cols)
            .ok_or_else(|| FormatError::InvalidShape(name.clone()))?;
        let tensor_bytes = if precision == Precision::F32 || rec.ndim == 1 {
            total
                .checked_mul(4)
                .ok_or_else(|| FormatError::InvalidShape(name.clone()))?
        } else {
            let stride = rec
                .cols
                .checked_add(31)
                .map(|v| v & !31)
                .ok_or_else(|| FormatError::InvalidShape(name.clone()))?;
            let data_bytes = rec
                .rows
                .checked_mul(stride)
                .ok_or_else(|| FormatError::InvalidShape(name.clone()))?;
            rec.rows
                .checked_mul(4)
                .and_then(|s| s.checked_add(data_bytes))
                .ok_or_else(|| FormatError::InvalidShape(name.clone()))?
        };
        total_bytes = total_bytes.checked_add(tensor_bytes).ok_or_else(|| {
            FormatError::InvalidConfig(format!("runtime weight bytes overflow at {name}"))
        })?;
        if total_bytes > MAX_WEIGHT_BYTES {
            return Err(FormatError::InvalidConfig(format!(
                "runtime weight size {total_bytes} bytes exceeds {MAX_WEIGHT_BYTES}"
            )));
        }
    }
    Ok(())
}

pub(super) enum ArchSource<'a> {
    Borrowed(&'a Archive),
    Owned(&'a mut Archive),
}

impl ArchSource<'_> {
    pub(super) fn contains(&self, name: &str) -> bool {
        match self {
            ArchSource::Borrowed(a) => a.tensors.contains_key(name),
            ArchSource::Owned(a) => a.tensors.contains_key(name),
        }
    }

    pub(super) fn take(&mut self, name: &str) -> Result<TensorRecord, FormatError> {
        match self {
            ArchSource::Borrowed(a) => a.tensors.get(name).cloned(),
            ArchSource::Owned(a) => a.tensors.remove(name),
        }
        .ok_or_else(|| FormatError::MissingTensor(name.to_owned()))
    }
}

fn record_to_1d(name: &str, rec: TensorRecord, expected: usize) -> Result<Vec<f32>, FormatError> {
    if rec.rows != expected || rec.cols != 1 {
        return Err(FormatError::ShapeMismatch {
            name: name.to_owned(),
            expected: (expected, 1),
            got: (rec.rows, rec.cols),
        });
    }
    match rec.data {
        TensorData::F32(v) => {
            if v.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: f32 payload mismatch"
                )));
            }
            check_finite_slice(&v, name, "f32_data")?;
            Ok(v)
        }
        TensorData::I8PerRow { scales, data } => {
            if scales.len() != expected || data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: i8 payload mismatch"
                )));
            }
            check_finite_slice(&scales, name, "i8_scales")?;
            Ok(data
                .iter()
                .zip(scales.iter())
                // Clamp -128 -> -127 to match PackedI8Matrix::from_raw_i8.
                .map(|(&q, &s)| (q.max(-127) as f32) * s)
                .collect())
        }
    }
}

fn record_to_linear(
    name: &str,
    rec: TensorRecord,
    rows: usize,
    cols: usize,
    precision: Precision,
) -> Result<Linear, FormatError> {
    if rec.rows != rows || rec.cols != cols {
        return Err(FormatError::ShapeMismatch {
            name: name.to_owned(),
            expected: (rows, cols),
            got: (rec.rows, rec.cols),
        });
    }
    let expected = rows
        .checked_mul(cols)
        .ok_or_else(|| FormatError::InvalidShape(name.to_owned()))?;
    match (rec.data, precision) {
        (TensorData::I8PerRow { scales, data }, Precision::I8) => {
            if scales.len() != rows || data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: i8 payload mismatch"
                )));
            }
            check_finite_slice(&scales, name, "i8_scales")?;
            Ok(Linear::I8(PackedI8Matrix::from_raw_i8(
                rows, cols, &data, scales,
            )))
        }
        (TensorData::I8PerRow { scales, data }, Precision::F32) => {
            if scales.len() != rows || data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: i8 payload mismatch"
                )));
            }
            check_finite_slice(&scales, name, "i8_scales")?;
            let mut w = Vec::with_capacity(expected);
            for (r, &s) in scales.iter().enumerate() {
                for &q in &data[r * cols..(r + 1) * cols] {
                    // Clamp -128 -> -127 to match PackedI8Matrix::from_raw_i8.
                    w.push((q.max(-127) as f32) * s);
                }
            }
            Ok(Linear::F32 {
                rows,
                cols,
                weight: w,
            })
        }
        (TensorData::F32(w), Precision::I8) => {
            if w.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: f32 payload mismatch"
                )));
            }
            check_finite_slice(&w, name, "f32_data")?;
            Ok(Linear::I8(PackedI8Matrix::from_f32(rows, cols, &w)))
        }
        (TensorData::F32(w), Precision::F32) => {
            if w.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: f32 payload mismatch"
                )));
            }
            check_finite_slice(&w, name, "f32_data")?;
            Ok(Linear::F32 {
                rows,
                cols,
                weight: w,
            })
        }
    }
}

#[cfg(test)]
pub(crate) fn take_1d(
    arch: &Archive,
    name: &str,
    expected: usize,
) -> Result<Vec<f32>, FormatError> {
    let rec = arch
        .tensors
        .get(name)
        .ok_or_else(|| FormatError::MissingTensor(name.to_owned()))?;
    record_to_1d(name, rec.clone(), expected)
}

#[cfg(test)]
pub(crate) fn take_linear(
    arch: &Archive,
    name: &str,
    rows: usize,
    cols: usize,
    precision: Precision,
) -> Result<Linear, FormatError> {
    let rec = arch
        .tensors
        .get(name)
        .ok_or_else(|| FormatError::MissingTensor(name.to_owned()))?;
    record_to_linear(name, rec.clone(), rows, cols, precision)
}

pub(super) fn take_1d_src(
    src: &mut ArchSource<'_>,
    name: &str,
    expected: usize,
) -> Result<Vec<f32>, FormatError> {
    record_to_1d(name, src.take(name)?, expected)
}

fn take_opt_1d_src(
    src: &mut ArchSource<'_>,
    name: &str,
    expected: usize,
) -> Result<Option<Vec<f32>>, FormatError> {
    if src.contains(name) {
        Ok(Some(take_1d_src(src, name, expected)?))
    } else {
        Ok(None)
    }
}

pub(super) fn take_linear_src(
    src: &mut ArchSource<'_>,
    name: &str,
    rows: usize,
    cols: usize,
    precision: Precision,
) -> Result<Linear, FormatError> {
    record_to_linear(name, src.take(name)?, rows, cols, precision)
}

pub(super) fn take_cond_pos_src(
    src: &mut ArchSource<'_>,
    d: usize,
    precision: Precision,
) -> Result<CondPos, FormatError> {
    for prefix in ["cond_pos", "head.cond_pos"] {
        let w1_name = format!("{prefix}.0.weight");
        if src.contains(&w1_name) {
            let w1 = take_linear_src(src, &w1_name, d, d, precision)?;
            let b1 = take_opt_1d_src(src, &format!("{prefix}.0.bias"), d)?;
            let w2 = take_linear_src(src, &format!("{prefix}.2.weight"), d, d, precision)?;
            let b2 = take_opt_1d_src(src, &format!("{prefix}.2.bias"), d)?;
            return Ok(CondPos::Mlp2 { w1, b1, w2, b2 });
        }
    }
    for prefix in ["cond_pos", "head.cond_pos"] {
        let w_name = format!("{prefix}.weight");
        if src.contains(&w_name) {
            let weight = take_linear_src(src, &w_name, d, d, precision)?;
            let bias = take_opt_1d_src(src, &format!("{prefix}.bias"), d)?;
            return Ok(CondPos::Linear { weight, bias });
        }
    }
    let weight = take_linear_src(src, "head.cond_pos_w", d, d, precision)?;
    Ok(CondPos::Linear { weight, bias: None })
}

pub(super) fn vec_record(v: &[f32]) -> TensorRecord {
    TensorRecord {
        ndim: 1,
        rows: v.len(),
        cols: 1,
        data: TensorData::F32(v.to_vec()),
    }
}
