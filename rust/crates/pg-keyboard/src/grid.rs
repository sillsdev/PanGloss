//! ISO 9995 key positions on a staggered grid, in key widths. Row E is the number row, D the Q row, C the home row, B the
//! bottom row; each row starts a little further right, as on a real keyboard.

/// The centre of the key at an ISO position (`E00`, `D01`, `C11`, `B07`), or `None` for a position that is not a character
/// key (space, `A03`).
pub fn key_position(iso: &str) -> Option<(f64, f64)> {
    let (row, number) = iso.split_at_checked(1)?;
    let (y, offset) = match row {
        "E" => (0.0, 0.0),
        "D" => (1.0, 0.5),
        "C" => (2.0, 0.75),
        "B" => (3.0, 1.25),
        _ => return None,
    };
    if number.len() != 2 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: f64 = number.parse().ok()?;
    Some((offset + n, y))
}

/// The distance between two keys' centres, in key widths.
pub fn key_distance(a: &str, b: &str) -> Option<f64> {
    let (ax, ay) = key_position(a)?;
    let (bx, by) = key_position(b)?;
    Some((ax - bx).hypot(ay - by))
}
