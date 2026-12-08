//! Positions into host text: UTF-16 code units, and the piecewise-linear map from decoded to raw text.

/// Where each UTF-16 unit of a text starts in its UTF-8 bytes. A unit inside a surrogate pair has no byte offset.
pub(crate) struct Utf16Index {
    byte_of: Vec<Option<usize>>,
}

impl Utf16Index {
    pub(crate) fn new(text: &str) -> Self {
        let mut byte_of = Vec::with_capacity(text.len() + 1);
        for (byte, ch) in text.char_indices() {
            byte_of.push(Some(byte));
            if ch.len_utf16() == 2 {
                byte_of.push(None);
            }
        }
        byte_of.push(Some(text.len()));
        Self { byte_of }
    }

    /// The text's length in UTF-16 units.
    pub(crate) fn len(&self) -> usize {
        self.byte_of.len() - 1
    }

    /// The UTF-8 offset of a UTF-16 position, or `None` when it is past the end or splits a surrogate pair.
    pub(crate) fn byte(&self, unit: usize) -> Option<usize> {
        self.byte_of.get(unit).copied().flatten()
    }
}

/// Sorted `[decoded, raw]` checkpoints, linear between them and the identity before the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OffsetMap {
    checkpoints: Vec<(usize, usize)>,
}

impl OffsetMap {
    pub(crate) const IDENTITY: OffsetMap = OffsetMap {
        checkpoints: Vec::new(),
    };

    /// `Err` names the first checkpoint that is out of order or past `decoded_len`.
    pub(crate) fn new(checkpoints: &[[u64; 2]], decoded_len: usize) -> Result<Self, String> {
        let mut out: Vec<(usize, usize)> = Vec::with_capacity(checkpoints.len());
        for (i, [decoded, raw]) in checkpoints.iter().enumerate() {
            let (decoded, raw) = (
                usize::try_from(*decoded).unwrap_or(usize::MAX),
                usize::try_from(*raw).unwrap_or(usize::MAX),
            );
            if decoded > decoded_len {
                return Err(format!(
                    "\"offsetMap\"[{i}]: decoded index {decoded} is past the text's {decoded_len} UTF-16 units"
                ));
            }
            if let Some(&(before_decoded, before_raw)) = out.last() {
                if decoded <= before_decoded {
                    return Err(format!(
                        "\"offsetMap\"[{i}]: decoded indexes must increase ({decoded} after {before_decoded})"
                    ));
                }
                if raw < before_raw {
                    return Err(format!(
                        "\"offsetMap\"[{i}]: raw offsets must not decrease ({raw} after {before_raw})"
                    ));
                }
            }
            out.push((decoded, raw));
        }
        Ok(Self { checkpoints: out })
    }

    pub(crate) fn raw(&self, decoded: usize) -> usize {
        match self.checkpoints.partition_point(|&(d, _)| d <= decoded) {
            0 => decoded,
            n => {
                let (d, r) = self.checkpoints[n - 1];
                r + (decoded - d)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_index_skips_the_middle_of_a_pair() {
        let index = Utf16Index::new("a\u{1f600}\u{301}b");
        assert_eq!(index.len(), 5);
        assert_eq!(index.byte(0), Some(0));
        assert_eq!(index.byte(1), Some(1));
        assert_eq!(index.byte(2), None);
        assert_eq!(index.byte(3), Some(5));
        assert_eq!(index.byte(5), Some(8));
        assert_eq!(index.byte(6), None);
    }

    #[test]
    fn the_map_is_linear_between_checkpoints_and_identity_before_the_first() {
        let map = OffsetMap::new(&[[2, 2], [3, 8], [6, 20]], 10).unwrap();
        let raw: Vec<usize> = (0..=8).map(|d| map.raw(d)).collect();
        assert_eq!(raw, [0, 1, 2, 8, 9, 10, 20, 21, 22]);
        assert_eq!(OffsetMap::IDENTITY.raw(7), 7);
    }

    #[test]
    fn a_map_out_of_order_or_past_the_text_is_refused() {
        assert!(OffsetMap::new(&[[3, 3], [3, 4]], 10).is_err());
        assert!(OffsetMap::new(&[[3, 9], [4, 8]], 10).is_err());
        assert!(OffsetMap::new(&[[11, 11]], 10).is_err());
        assert!(OffsetMap::new(&[[10, 11]], 10).is_ok());
    }
}
