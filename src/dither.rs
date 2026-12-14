//! Ordered (Bayer) dithering: the "ditherpunk" texture used wherever a
//! gradient would otherwise be drawn smoothly. A GPUI-free copy of the
//! threshold half of bark's `dither.rs`.

/// Standard 8x8 Bayer threshold matrix.
const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// The Bayer threshold at cell (`x`, `y`), strictly between 0 and 1.
pub fn threshold(x: usize, y: usize) -> f32 {
    (f32::from(BAYER8[y % 8][x % 8]) + 0.5) / 64.0
}

/// Picks a palette level (`0..levels`) for `value` at cell (`x`, `y`).
///
/// `value` is clamped to `0.0..=1.0`. Between two neighbouring levels, the
/// Bayer threshold at the cell decides which one this cell shows, so a run of
/// cells averages out to `value`.
// Levels and the fractional part are small and non-negative, so these casts
// cannot lose anything that matters.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn level(value: f32, x: usize, y: usize, levels: usize) -> usize {
    if levels < 2 {
        return 0;
    }

    let top = levels - 1;
    let scaled = value.clamp(0.0, 1.0) * top as f32;
    let lower = scaled.floor();

    let level = lower as usize + usize::from(scaled - lower > threshold(x, y));
    level.min(top)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells() -> impl Iterator<Item = (usize, usize)> {
        (0..8).flat_map(|y| (0..8).map(move |x| (x, y)))
    }

    #[test]
    fn zero_is_bottom_level_everywhere() {
        assert!(cells().all(|(x, y)| level(0.0, x, y, 6) == 0));
    }

    #[test]
    fn one_is_top_level_everywhere() {
        assert!(cells().all(|(x, y)| level(1.0, x, y, 6) == 5));
    }

    #[test]
    fn value_k_over_64_lights_exactly_k_cells() {
        // Pins BAYER8 as a permutation of 0..64 and the strict threshold.
        for k in 0..=64_u8 {
            let value = f32::from(k) / 64.0;
            let lit = cells().filter(|&(x, y)| level(value, x, y, 2) == 1).count();
            assert_eq!(lit, usize::from(k));
        }
    }

    #[test]
    fn fewer_than_two_levels_is_always_zero() {
        assert_eq!(level(0.9, 1, 1, 1), 0);
        assert_eq!(level(0.9, 1, 1, 0), 0);
    }

    #[test]
    fn never_decreases_as_value_rises() {
        for (x, y) in cells() {
            let levels: Vec<_> = (0..=100_u8)
                .map(|step| level(f32::from(step) / 100.0, x, y, 6))
                .collect();
            assert!(levels.windows(2).all(|pair| pair[0] <= pair[1]));
        }
    }

    #[test]
    fn clamps_out_of_range_values() {
        assert_eq!(level(-1.0, 3, 5, 6), 0);
        assert_eq!(level(2.0, 3, 5, 6), 5);
    }

    #[test]
    fn pattern_repeats_every_eight_cells() {
        for (x, y) in cells() {
            assert_eq!(level(0.37, x, y, 6), level(0.37, x + 8, y + 16, 6));
        }
    }
}
