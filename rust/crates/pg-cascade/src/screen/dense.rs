//! Generation-stamped dense `(layer_state, word_state)` -> `node_id` index, cleared only on `u32::MAX` wrap-around.

use super::DENSE_LIMIT;

/// Packed generation-stamped dense index reused across pre-images.
pub(crate) struct DenseIndex {
    cells: Vec<u64>,
    stamp: u32,
    limit: usize,
}

impl Default for DenseIndex {
    fn default() -> Self {
        Self::with_limit(DENSE_LIMIT)
    }
}

impl DenseIndex {
    /// Bytes per cell in the backing `Vec<u64>`.
    pub(crate) const CELL_BYTES: u64 = 8;

    pub(crate) fn with_limit(limit: usize) -> Self {
        DenseIndex {
            cells: Vec::new(),
            stamp: 0,
            limit,
        }
    }

    /// Cell count to allocate for `(nq, na)`, or `0` when the product exceeds `limit` (fall back to hash map).
    pub(crate) fn cells_for(&self, nq: usize, na: usize) -> usize {
        nq.checked_mul(na)
            .filter(|&c| c > 0 && c <= self.limit)
            .unwrap_or(0)
    }

    /// Starts a new generation and ensures at least `cells_needed` slots exist.
    pub(crate) fn begin(&mut self, cells_needed: usize) {
        if self.stamp == u32::MAX {
            self.cells.fill(0);
            self.stamp = 1;
        } else {
            self.stamp += 1;
        }
        if self.cells.len() < cells_needed {
            self.cells.resize(cells_needed, 0);
        }
    }

    /// Looks up `index` in the current generation, calling `alloc` on a miss.
    #[inline]
    pub(crate) fn get_or_insert(&mut self, index: usize, alloc: impl FnOnce() -> u32) -> u32 {
        let tag = u64::from(self.stamp) << 32;
        let cell = &mut self.cells[index];
        if (*cell & !0xFFFF_FFFFu64) != tag {
            let id = alloc();
            *cell = tag | u64::from(id);
            id
        } else {
            *cell as u32
        }
    }

    /// Drops capacity beyond `max_cells` after an unusually large pre-image.
    pub(crate) fn trim(&mut self, max_cells: usize) {
        if self.cells.capacity() > max_cells {
            // Remaining cells retain stamps <= self.stamp, so the next begin() still invalidates them.
            self.cells.truncate(max_cells);
            self.cells.shrink_to_fit();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_stamp_for_test(&mut self, stamp: u32) {
        self.stamp = stamp;
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.cells.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::DenseIndex;

    #[test]
    fn begin_wraps_u32_max_and_invalidates_prior_entries() {
        let mut dense = DenseIndex::with_limit(64);
        dense.set_stamp_for_test(u32::MAX - 2);

        dense.begin(8);
        assert_eq!(dense.get_or_insert(3, || 11), 11);
        assert_eq!(dense.get_or_insert(3, || 99), 11);

        // Next generation reaches u32::MAX; old cell 3 is stale while newly written cell 5 hits.
        dense.begin(8);
        assert_eq!(dense.get_or_insert(3, || 22), 22);
        assert_eq!(dense.get_or_insert(5, || 33), 33);
        assert_eq!(dense.get_or_insert(5, || 99), 33);

        // Wrapping past u32::MAX zeroes all cells and restarts stamp at 1.
        dense.begin(8);
        assert_eq!(dense.get_or_insert(3, || 44), 44);
        assert_eq!(dense.get_or_insert(5, || 55), 55);
        assert_eq!(dense.get_or_insert(5, || 99), 55);
    }

    #[test]
    fn trim_drops_excess_capacity_without_losing_generation_safety() {
        let mut dense = DenseIndex::with_limit(1 << 20);
        dense.begin(4096);
        assert_eq!(dense.get_or_insert(7, || 10), 10);
        assert_eq!(dense.get_or_insert(4000, || 20), 20);
        assert!(dense.capacity() >= 4096);

        dense.trim(64);
        assert!(dense.capacity() <= 64);

        dense.begin(4096);
        assert_eq!(dense.get_or_insert(7, || 30), 30);
        assert_eq!(dense.get_or_insert(4000, || 40), 40);
    }
}
