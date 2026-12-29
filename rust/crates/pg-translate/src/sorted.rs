//! Lists kept in order, used instead of sets and sorts so that little code is generated per type.

use std::cmp::Ordering;

/// Puts `item` into an ascending list without repeats; false when it was there already.
pub(crate) fn insert_new<T: Ord>(list: &mut Vec<T>, item: T) -> bool {
    match list.binary_search(&item) {
        Ok(_) => false,
        Err(at) => {
            list.insert(at, item);
            true
        }
    }
}

/// Puts `item` after every item that is not greater, so equal items stay in the order they came.
pub(crate) fn insert_by<T>(list: &mut Vec<T>, item: T, order: impl Fn(&T, &T) -> Ordering) {
    let at = list.partition_point(|held| order(held, &item) != Ordering::Greater);
    list.insert(at, item);
}
