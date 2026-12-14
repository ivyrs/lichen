//! The wallpaper pipeline: a light-to-dark field over a grid of cells, tone
//! (brightness and contrast), Bayer dithering into palette indices, and
//! expansion into pixels. GPUI-free; `backdrop` owns the window side.
//!
//! This is bark's `wallpaper.rs` with the config-specific palette lookup
//! moved out, so it only depends on `dither` and `image` and the two
//! projects could share it as a crate.

use crate::dither;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, RgbaImage};
use std::path::{Path, PathBuf};

/// Dithered cells as palette indices, row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<u8>,
}

/// Cells needed to cover `width` x `height` pixels, rounding up. A `cell_px`
/// of 0 is treated as 1.
pub fn grid_size(width: u32, height: u32, cell_px: u32) -> (usize, usize) {
    let cell = cell_px.max(1);
    (
        width.div_ceil(cell) as usize,
        height.div_ceil(cell) as usize,
    )
}

/// `SplitMix64`: the seed expander and the mixer behind `seed_for`.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// Uniform in `0.0..1.0`.
    #[allow(clippy::cast_precision_loss)] // 53 bits fit an f64 exactly
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Classic 2D gradient (Perlin) noise with a seeded permutation.
struct Noise {
    perm: [u8; 512],
    gradients: [(f32, f32); 256],
}

impl Noise {
    #[allow(clippy::cast_possible_truncation)] // values are in range by construction
    fn new(seed: u64) -> Self {
        let mut rng = SplitMix64(seed);

        let mut gradients = [(0.0, 0.0); 256];
        for gradient in &mut gradients {
            let angle = rng.unit() * std::f64::consts::TAU;
            *gradient = (angle.cos() as f32, angle.sin() as f32);
        }

        let mut shuffled: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in (1..256).rev() {
            let j = (rng.next() % (i as u64 + 1)) as usize;
            shuffled.swap(i, j);
        }

        let mut perm = [0; 512];
        perm[..256].copy_from_slice(&shuffled);
        perm[256..].copy_from_slice(&shuffled);

        Self { perm, gradients }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn at(&self, x: f32, y: f32) -> f32 {
        let (fx, fy) = (x.floor(), y.floor());
        let (xi, yi) = ((fx as i64 & 255) as usize, (fy as i64 & 255) as usize);
        let (dx, dy) = (x - fx, y - fy);

        let corner = |cx: usize, cy: usize, ox: f32, oy: f32| {
            let hash = self.perm[xi + cx + usize::from(self.perm[yi + cy])];
            let (gx, gy) = self.gradients[usize::from(hash)];
            gx * ox + gy * oy
        };
        let n00 = corner(0, 0, dx, dy);
        let n10 = corner(1, 0, dx - 1.0, dy);
        let n01 = corner(0, 1, dx, dy - 1.0);
        let n11 = corner(1, 1, dx - 1.0, dy - 1.0);

        let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
        let (u, v) = (fade(dx), fade(dy));
        (n00 * (1.0 - u) + n10 * u) * (1.0 - v) + (n01 * (1.0 - u) + n11 * u) * v
    }

    /// Fractal sum: each octave doubles the frequency and halves the weight.
    /// Cell `(x, y)` is sampled at `k` noise units per cell, and octave `i` is
    /// moved `1 + i * morph` times as far as `motion`'s offset, so the octaves
    /// slide at different speeds and the shapes change as well as travel.
    fn fbm(&self, x: f32, y: f32, k: f32, octaves: u32, motion: Motion) -> f32 {
        let (mut sum, mut amplitude, mut frequency) = (0.0, 0.5, 1.0);
        let mut reach = 1.0;
        for _ in 0..octaves {
            let (ox, oy) = (x + motion.dx * reach, y + motion.dy * reach);
            sum += amplitude * self.at(ox * k * frequency, oy * k * frequency);
            frequency *= 2.0;
            amplitude *= 0.5;
            reach += motion.morph;
        }
        sum
    }
}

/// How far the noise domain has moved, in cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub dx: f32,
    pub dy: f32,
    /// How much further each octave moves than the one before, as a fraction
    /// of the offset.
    pub morph: f32,
}

impl Motion {
    /// No movement: the static field.
    pub const STILL: Self = Self {
        dx: 0.0,
        dy: 0.0,
        morph: 0.0,
    };

    /// Where `minutes` of drift at `drift` cells a minute has got to: along x,
    /// and a little along y.
    pub fn at(minutes: f32, drift: f32, morph: f32) -> Self {
        let dx = minutes * drift;
        Self {
            dx,
            dy: 0.35 * dx,
            morph,
        }
    }
}

/// Noise units per cell: `scale` is roughly how many large features span the
/// longer side.
#[allow(clippy::cast_precision_loss)] // grid sizes are small
fn noise_step(scale: f32, cols: usize, rows: usize) -> f32 {
    scale / cols.max(rows).max(1) as f32 * 1.6
}

/// Fractal-noise "blobs" as a light-to-dark field (`0.0..=1.0`). `scale` is
/// roughly how many large blobs span the longer side.
#[allow(clippy::cast_precision_loss)] // grid sizes are small
pub fn blobs(seed: u64, cols: usize, rows: usize, scale: f32, motion: Motion) -> Vec<f32> {
    let noise = Noise::new(seed);
    let step = noise_step(scale, cols, rows);

    let mut field = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        for x in 0..cols {
            let value = noise.fbm(x as f32, y as f32, step, 3, motion) * 1.6 + 0.5;
            field.push(value.clamp(0.0, 1.0));
        }
    }
    field
}

/// Flow lines as a light-to-dark field (`0.0..=1.0`): a sine ridge pattern
/// bent by a warping noise and faded by a second, fixed one. `scale` is
/// roughly how many large features span the longer side.
#[allow(clippy::cast_precision_loss)] // grid sizes are small
pub fn flow(seed: u64, cols: usize, rows: usize, scale: f32, motion: Motion) -> Vec<f32> {
    let warp = Noise::new(seed);
    // The fade noise never drifts.
    let fade = Noise::new(seed.wrapping_add(99));
    let step = noise_step(scale, cols, rows);

    let mut field = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        for x in 0..cols {
            let (xs, ys) = (x as f32, y as f32);
            let bend = warp.fbm(xs, ys, step * 0.6, 4, motion) * 6.0;
            let strength = 0.6 + 0.4 * (fade.fbm(xs, ys, step, 2, Motion::STILL) * 4.0).tanh();
            let ridge = ((3.0 * xs * step + bend) * 1.2 * std::f32::consts::PI).sin();
            field.push((0.5 + 0.5 * ridge * strength).clamp(0.0, 1.0));
        }
    }
    field
}

/// A photo as a light-to-dark field: cover-cropped to the grid's aspect
/// ratio, resized to one pixel per cell, then Rec. 709 luminance.
pub fn photo(image: &DynamicImage, cols: usize, rows: usize) -> Vec<f32> {
    let (Ok(width), Ok(height)) = (u32::try_from(cols), u32::try_from(rows)) else {
        return Vec::new();
    };
    if width == 0 || height == 0 {
        return Vec::new();
    }

    image
        .resize_to_fill(width, height, FilterType::Triangle)
        .to_rgb8()
        .pixels()
        .map(|pixel| {
            let [r, g, b] = pixel.0.map(f32::from);
            (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0
        })
        .collect()
}

/// Applies brightness and contrast about mid-grey, then clamps to `0..=1`.
pub fn tone(field: &mut [f32], brightness: f32, contrast: f32) {
    for value in field {
        *value = ((*value - 0.5) * contrast + 0.5 + brightness).clamp(0.0, 1.0);
    }
}

/// Dithers `field` (row-major, `cols` wide) into palette indices.
pub fn dither(field: &[f32], cols: usize, rows: usize, levels: usize) -> Grid {
    let cells = field
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let (x, y) = (index % cols.max(1), index / cols.max(1));
            u8::try_from(dither::level(*value, x, y, levels)).unwrap_or(u8::MAX)
        })
        .collect();
    Grid { cols, rows, cells }
}

/// A frame of the Bayer dissolve: cells switch from `old` to `new` in Bayer
/// threshold order as `step` goes from 0 to `steps`. Grids of different sizes
/// cannot be mixed, so those give `new`.
#[allow(clippy::cast_precision_loss)] // step counts are tiny
pub fn dissolve(old: &Grid, new: &Grid, step: u32, steps: u32) -> Grid {
    if old.cols != new.cols || old.rows != new.rows || steps == 0 || step >= steps {
        return new.clone();
    }

    let progress = step as f32 / steps as f32;
    let cells = old
        .cells
        .iter()
        .zip(&new.cells)
        .enumerate()
        .map(|(index, (&before, &after))| {
            let (x, y) = (index % new.cols.max(1), index / new.cols.max(1));
            if dither::threshold(x, y) < progress {
                after
            } else {
                before
            }
        })
        .collect();
    Grid {
        cells,
        ..new.clone()
    }
}

/// The frames of a dissolve from `old` to `new` for steps `1..=steps`; the
/// last one is `new`.
pub fn transition(old: &Grid, new: &Grid, steps: u32) -> Vec<Grid> {
    (1..=steps)
        .map(|step| dissolve(old, new, step, steps))
        .collect()
}

/// Expands `grid` into `width` x `height` pixels of `cell_px` squares, using
/// `palette` (`0xRRGGBB`); cells at the right and bottom edges are cropped.
///
/// The bytes are **BGRA**, not RGBA, because that is what GPUI's
/// `RenderImage` expects; `RgbaImage` is only the container.
pub fn pixels(grid: &Grid, cell_px: u32, width: u32, height: u32, palette: &[u32]) -> RgbaImage {
    let cell = cell_px.max(1) as usize;
    let bgra = |index: u8| {
        let colour = palette
            .get(usize::from(index))
            .or(palette.last())
            .copied()
            .unwrap_or(0);
        let [_, r, g, b] = colour.to_be_bytes();
        [b, g, r, 0xff]
    };

    let mut buffer = Vec::with_capacity(width as usize * height as usize * 4);
    let mut row = Vec::with_capacity(width as usize * 4);
    for y in 0..height as usize {
        // Every pixel row inside one cell row is identical.
        if y % cell == 0 {
            row.clear();
            for x in 0..width as usize {
                let index = (y / cell) * grid.cols + x / cell;
                row.extend_from_slice(&bgra(grid.cells.get(index).copied().unwrap_or(0)));
            }
        }
        buffer.extend_from_slice(&row);
    }

    RgbaImage::from_raw(width, height, buffer).unwrap_or_else(|| RgbaImage::new(width, height))
}

/// A seed for one output in one generation: stable within a run, different
/// per output and per generation.
pub fn seed_for(generation: u64, output: &str) -> u64 {
    output
        .bytes()
        .fold(mix(generation), |state, byte| mix(state ^ u64::from(byte)))
}

/// Decodes the picture at `path`, turned upright by its EXIF orientation
/// (phones store portrait photos sideways and say so there).
pub fn load_picture(path: &Path) -> Result<DynamicImage, image::ImageError> {
    let mut decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// Pictures (`png`, `jpg`, `jpeg`) directly inside `dir`, sorted by path.
/// Any IO error gives an empty list.
pub fn photos_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut photos: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.extension().is_some_and(|extension| {
                    ["png", "jpg", "jpeg"]
                        .iter()
                        .any(|wanted| extension.eq_ignore_ascii_case(wanted))
                })
        })
        .collect();
    photos.sort();
    photos
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ACCENT, CANVAS};
    use image::{ImageBuffer, Luma};
    use std::fs;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// bark's (and lichen's) default look: brightness, contrast, cell size,
    /// scale and the duotone palette.
    const BRIGHTNESS: f32 = -0.45;
    const CONTRAST: f32 = 0.5;
    const CELL: u32 = 4;
    const SCALE: f32 = 3.0;
    const DUOTONE: [u32; 2] = [CANVAS, ACCENT];

    fn uniform(value: u8, cols: usize, rows: usize) -> Grid {
        Grid {
            cols,
            rows,
            cells: vec![value; cols * rows],
        }
    }

    #[test]
    fn grid_size_rounds_up() {
        assert_eq!(grid_size(1920, 1080, 6), (320, 180));
        assert_eq!(grid_size(1921, 1080, 6), (321, 180));
        assert_eq!(grid_size(10, 10, 0), (10, 10));
    }

    #[test]
    fn same_seed_same_field() {
        assert_eq!(
            blobs(7, 64, 36, 2.0, Motion::STILL),
            blobs(7, 64, 36, 2.0, Motion::STILL)
        );
    }

    #[test]
    fn motion_still_matches_static() {
        // Sampled from `blobs(9005, 64, 36, 2.0)` before it took a `Motion`.
        let expected = [
            (0, 0.5),
            (1, 0.439_480_75),
            (63, 0.557_409_35),
            (64, 0.584_596_3),
            (500, 0.307_607_1),
            (777, 0.817_392),
            (1000, 0.898_647_6),
            (1500, 0.283_948_6),
            (2000, 0.414_916_04),
            (2303, 0.579_246_6),
        ];
        let field = blobs(9005, 64, 36, 2.0, Motion::STILL);
        for (index, value) in expected {
            assert_eq!(field[index], value, "cell {index}");
        }
    }

    #[test]
    fn flow_stays_in_range_and_is_deterministic() {
        let field = flow(3, 64, 36, 3.0, Motion::STILL);
        assert_eq!(field.len(), 64 * 36);
        assert!(field.iter().all(|value| (0.0..=1.0).contains(value)));
        assert_eq!(field, flow(3, 64, 36, 3.0, Motion::STILL));
        assert_ne!(field, flow(4, 64, 36, 3.0, Motion::STILL));
        // Not flat: the lines span most of the range.
        assert!(field.iter().any(|&value| value < 0.2));
        assert!(field.iter().any(|&value| value > 0.8));
    }

    #[test]
    fn motion_at_moves_along_a_shallow_slope() {
        let motion = Motion::at(2.0, 30.0, 0.3);
        assert!((motion.dx - 60.0).abs() < 1e-4);
        assert!((motion.dy - 21.0).abs() < 1e-4);
        assert!((motion.morph - 0.3).abs() < 1e-6);
        assert_eq!(Motion::at(0.0, 30.0, 0.3).dx, 0.0);
    }

    #[test]
    fn drift_changes_the_field() {
        let moved = Motion::at(1.0, 30.0, 0.3);
        assert_ne!(
            blobs(9005, 64, 36, 3.0, Motion::STILL),
            blobs(9005, 64, 36, 3.0, moved)
        );
        assert_ne!(
            flow(9005, 64, 36, 3.0, Motion::STILL),
            flow(9005, 64, 36, 3.0, moved)
        );
    }

    #[test]
    fn drift_is_continuous() {
        let (before, after) = (
            Motion::at(0.0, 30.0, 0.3),
            Motion::at(1.0 / 360.0, 30.0, 0.3),
        );
        let grid = |mut field: Vec<f32>| {
            tone(&mut field, BRIGHTNESS, CONTRAST);
            dither(&field, 64, 36, DUOTONE.len())
        };

        for (name, a, b) in [
            (
                "blobs",
                blobs(9005, 64, 36, 3.0, before),
                blobs(9005, 64, 36, 3.0, after),
            ),
            (
                "flow",
                flow(9005, 64, 36, 3.0, before),
                flow(9005, 64, 36, 3.0, after),
            ),
        ] {
            let (a, b) = (grid(a), grid(b));
            let changed = a.cells.iter().zip(&b.cells).filter(|(x, y)| x != y).count();
            assert!(
                changed * 20 <= a.cells.len(),
                "{name}: {changed} cells changed"
            );
        }
    }

    #[test]
    fn different_seed_differs() {
        assert_ne!(
            blobs(7, 64, 36, 2.0, Motion::STILL),
            blobs(8, 64, 36, 2.0, Motion::STILL)
        );
    }

    #[test]
    fn blobs_stay_in_range() {
        let field = blobs(3, 64, 36, 2.0, Motion::STILL);
        assert_eq!(field.len(), 64 * 36);
        assert!(field.iter().all(|value| (0.0..=1.0).contains(value)));
    }

    #[test]
    fn tone_matches_prototype() {
        let mut field = [0.5];
        tone(&mut field, -0.45, 0.5);
        assert!((field[0] - 0.05).abs() < 1e-6);

        let mut field = [1.0];
        tone(&mut field, 0.0, 0.5);
        assert!((field[0] - 0.75).abs() < 1e-6);

        let mut field = [0.0];
        tone(&mut field, -1.0, 1.0);
        assert!(field[0].abs() < 1e-6);
    }

    #[test]
    fn dither_extremes() {
        let dark = dither(&[0.0; 64], 8, 8, 6);
        assert!(dark.cells.iter().all(|&cell| cell == 0));

        let light = dither(&[1.0; 64], 8, 8, 6);
        assert!(light.cells.iter().all(|&cell| cell == 5));
    }

    #[test]
    fn dissolve_ends_and_half() {
        let (old, new) = (uniform(0, 8, 8), uniform(1, 8, 8));
        assert_eq!(dissolve(&old, &new, 0, 8), old);
        assert_eq!(dissolve(&old, &new, 8, 8), new);

        let half = dissolve(&old, &new, 4, 8);
        assert_eq!(
            half.cells
                .iter()
                .map(|&cell| usize::from(cell))
                .sum::<usize>(),
            32
        );
    }

    #[test]
    fn transition_has_eight_frames_ending_new() {
        let (old, new) = (uniform(0, 8, 8), uniform(1, 8, 8));
        let frames = transition(&old, &new, 8);

        assert_eq!(frames.len(), 8);
        assert_eq!(frames.last(), Some(&new));

        let lit = |frame: &Grid| {
            frame
                .cells
                .iter()
                .map(|&cell| usize::from(cell))
                .sum::<usize>()
        };
        assert!(frames.windows(2).all(|pair| lit(&pair[0]) <= lit(&pair[1])));
    }

    #[test]
    fn dissolve_of_different_sizes_is_new() {
        let (old, new) = (uniform(0, 4, 4), uniform(1, 8, 8));
        assert_eq!(dissolve(&old, &new, 0, 8), new);
    }

    #[test]
    fn pixels_exact_size_and_blocks() {
        let grid = Grid {
            cols: 2,
            rows: 1,
            cells: vec![0, 1],
        };
        let image = pixels(&grid, 3, 5, 3, &[0x0011_2233, 0x00aa_bbcc]);

        assert_eq!((image.width(), image.height()), (5, 3));
        assert_eq!(image.get_pixel(0, 0).0, [0x33, 0x22, 0x11, 0xff]);
        assert_eq!(image.get_pixel(2, 2).0, [0x33, 0x22, 0x11, 0xff]);
        assert_eq!(image.get_pixel(3, 0).0, [0xcc, 0xbb, 0xaa, 0xff]);
        assert_eq!(image.get_pixel(4, 2).0, [0xcc, 0xbb, 0xaa, 0xff]);
    }

    #[test]
    fn seed_differs_per_output() {
        assert_ne!(seed_for(1, "DP-1"), seed_for(1, "eDP-1"));
        assert_ne!(seed_for(1, "DP-1"), seed_for(2, "DP-1"));
        assert_eq!(seed_for(1, "DP-1"), seed_for(1, "DP-1"));
    }

    /// A fresh empty directory under the system temp dir.
    fn scratch(name: &str) -> Result<PathBuf, std::io::Error> {
        let dir = std::env::temp_dir().join(format!("lichen-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn photos_in_filters_and_sorts() -> TestResult {
        let dir = scratch("photos")?;
        for name in ["b.JPG", "a.png", "c.txt"] {
            fs::write(dir.join(name), b"")?;
        }
        fs::create_dir(dir.join("d.png"))?;

        assert_eq!(photos_in(&dir), vec![dir.join("a.png"), dir.join("b.JPG")]);

        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn load_picture_reads_a_plain_png() -> TestResult {
        let dir = scratch("load-png")?;
        let path = dir.join("a.png");
        RgbaImage::new(4, 2).save(&path)?;

        let picture = load_picture(&path)?;
        assert_eq!((picture.width(), picture.height()), (4, 2));

        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn load_picture_applies_exif_orientation() -> TestResult {
        let dir = scratch("load-exif")?;
        let path = dir.join("a.jpg");

        // A 4x2 JPEG, then an EXIF block saying "rotate 90 degrees" (6)
        // spliced in right after the start-of-image marker.
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(
            &[128; 4 * 2 * 3],
            4,
            2,
            image::ExtendedColorType::Rgb8,
        )?;
        let mut exif: Vec<u8> = b"Exif\0\0MM\0\x2a\0\0\0\x08".to_vec();
        // One entry: tag 0x0112 (orientation), type SHORT, count 1, value 6.
        exif.extend([
            0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        let length = u16::try_from(exif.len() + 2)?;
        let mut tagged = vec![0xff, 0xd8, 0xff, 0xe1];
        tagged.extend(length.to_be_bytes());
        tagged.extend(exif);
        tagged.extend(&jpeg[2..]);
        fs::write(&path, tagged)?;

        let picture = load_picture(&path)?;
        assert_eq!((picture.width(), picture.height()), (2, 4));

        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn photos_in_missing_dir_is_empty() {
        assert_eq!(
            photos_in(Path::new("/nonexistent/lichen/photos")),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn photo_is_cover_cropped() {
        // 4x2, black left half and white right half, onto a square 2x2 grid.
        let image: ImageBuffer<Luma<u8>, _> =
            ImageBuffer::from_fn(4, 2, |x, _| Luma([if x < 2 { 0 } else { 255 }]));
        let field = photo(&DynamicImage::ImageLuma8(image), 2, 2);

        assert_eq!(field.len(), 4);
        assert!(field[0] < 0.1 && field[2] < 0.1);
        assert!(field[1] > 0.9 && field[3] > 0.9);
    }

    /// Writes `image` as an ordinary RGBA PNG (the buffer holds BGRA).
    fn save_preview(image: &RgbaImage, path: &Path) -> TestResult {
        let mut rgba = image.clone();
        for pixel in rgba.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        rgba.save(path)?;
        println!("wrote {}", path.display());
        Ok(())
    }

    /// Renders the default look to a PNG for a human to look at:
    /// `cargo test wallpaper::tests::preview_png -- --ignored`.
    #[test]
    #[ignore = "writes a preview image to the temp dir"]
    fn preview_png() -> TestResult {
        let (cols, rows) = grid_size(1920, 1080, CELL);
        let mut field = flow(9005, cols, rows, SCALE, Motion::STILL);
        tone(&mut field, BRIGHTNESS, CONTRAST);
        let grid = dither(&field, cols, rows, DUOTONE.len());
        let image = pixels(&grid, CELL, 1920, 1080, &DUOTONE);
        save_preview(
            &image,
            &std::env::temp_dir().join("lichen-wallpaper-preview.png"),
        )
    }
}
