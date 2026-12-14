//! The wallpaper behind the login: bark's backdrop, as an element of the
//! greeter's one window instead of a layer-shell surface per output.
//!
//! Frames render on the background executor at the window's physical size.
//! The first frame dissolves in from the bare canvas in Bayer order, then a
//! generated wallpaper drifts, a few frames a second, as bark's does.

use crate::config::{Palette, Source, Wallpaper};
use crate::theme::Theme;
use crate::ui::Settings;
use crate::wallpaper::{self, Grid, Motion};
use gpui::{
    AppContext, Context, ImageSource, IntoElement, ObjectFit, ParentElement, Pixels, Render,
    RenderImage, Size, Styled, StyledImage, Task, Window, div, img, rgb,
};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Frames in the opening dissolve, and the time between them.
const TRANSITION_STEPS: u32 = 8;
const TRANSITION_FRAME: Duration = Duration::from_millis(125);

/// The drift clock wraps after this long, so the noise coordinates stay
/// small enough for `f32` to keep its precision.
const DRIFT_WRAP: Duration = Duration::from_hours(6);

/// Physical width, height and cell size a frame was rendered for.
type Key = (u32, u32, u32);

/// The colours (`0xRRGGBB`, darkest first) the wallpaper is dithered into.
pub fn palette(palette: Palette, theme: &Theme) -> Vec<u32> {
    match palette {
        Palette::Duotone => vec![theme.canvas, theme.accent],
        Palette::Ramp => theme.ramp.clone(),
    }
}

/// Time between drift frames at `steps` a second.
fn step_interval(steps: u32) -> Duration {
    Duration::from_millis(u64::from(1000 / steps.max(1)))
}

/// How long until the next drift step, `elapsed` after the loop started.
/// Steps fall on multiples of `interval`, so a late step does not make the
/// next one follow straight away.
fn until_next_step(elapsed: Duration, interval: Duration) -> Duration {
    let interval = interval.max(Duration::from_millis(1));
    let late = elapsed.as_nanos() % interval.as_nanos();
    interval.saturating_sub(Duration::from_nanos(
        u64::try_from(late).unwrap_or_default(),
    ))
}

/// Minutes of drift after `elapsed`, wrapping at `DRIFT_WRAP`.
fn drift_minutes(elapsed: Duration) -> f32 {
    Duration::new(
        elapsed.as_secs() % DRIFT_WRAP.as_secs(),
        elapsed.subsec_nanos(),
    )
    .as_secs_f32()
        / 60.0
}

/// Physical pixels covered by a `viewport` of logical pixels at `scale`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped at 0; screens are small
fn physical_size(viewport: Size<Pixels>, scale: f32) -> (u32, u32) {
    let to_physical = |logical: Pixels| (f32::from(logical) * scale).round().max(0.0) as u32;
    (to_physical(viewport.width), to_physical(viewport.height))
}

/// A cell of `cell` logical pixels, in physical pixels. Never zero.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)] // cells are small and positive
fn cell_px(cell: u32, scale: f32) -> u32 {
    ((cell as f32 * scale).round() as u32).max(1)
}

/// The settings a frame is rendered from, copied off the global so the
/// background executor can own them.
#[derive(Clone)]
struct Look {
    wallpaper: Wallpaper,
    colours: Vec<u32>,
    seed: u64,
}

pub struct Backdrop {
    look: Look,
    /// The dithered cells on screen, kept for the dissolve.
    grid: Option<Grid>,
    image: Option<Arc<RenderImage>>,
    /// What `image` is for (or heading to, during the dissolve).
    rendered: Option<Key>,
    /// What is rendering, and the task doing it; dropping it cancels.
    rendering: Option<(Key, Task<()>)>,
    transition: Option<Task<()>>,
    drift: Option<Task<()>>,
}

impl Backdrop {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = cx.global::<Settings>();
        let wallpaper = settings.config.wallpaper.clone();
        let colours = palette(wallpaper.palette, &settings.config.theme);
        // A different wallpaper each time the greeter starts.
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        Self {
            look: Look {
                wallpaper,
                colours,
                seed: wallpaper::seed_for(seed, "lichen"),
            },
            grid: None,
            image: None,
            rendered: None,
            rendering: None,
            transition: None,
            drift: None,
        }
    }

    fn render_in_background(
        &mut self,
        key: Key,
        scale: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let look = self.look.clone();
        let task = cx.background_spawn(async move { frame(&look, key, scale, Motion::STILL) });
        let task = cx.spawn_in(window, async move |this, cx| {
            let (grid, image) = task.await;
            this.update_in(cx, |this, window, cx| {
                this.show(key, grid, image, scale, window, cx);
            })
            .ok();
        });
        self.rendering = Some((key, task));
    }

    /// Shows a rendered wallpaper: dissolving in over whatever was there
    /// (the bare canvas at first), then drifting.
    fn show(
        &mut self,
        key: Key,
        grid: Grid,
        image: Arc<RenderImage>,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self
            .grid
            .clone()
            .filter(|old| (old.cols, old.rows) == (grid.cols, grid.rows))
            .unwrap_or_else(|| Grid {
                cols: grid.cols,
                rows: grid.rows,
                cells: vec![0; grid.cells.len()],
            });
        let first = self.rendered.is_none();
        self.rendered = Some(key);
        self.transition = None;
        self.drift = None;

        if first {
            self.dissolve(old, grid, image, scale, key, window, cx);
        } else {
            // A resize: no need to make a show of it.
            self.set_frame(grid, image, window, cx);
            self.start_drift(key, scale, window, cx);
        }
    }

    fn set_frame(
        &mut self,
        grid: Grid,
        image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grid = Some(grid);
        if let Some(old) = self.image.replace(image) {
            // Still on screen until the next frame; gpui defers the drop.
            window.drop_image(old).ok();
        }
        cx.notify();
    }

    /// Plays the dissolve from `old` to `new`, a frame every
    /// `TRANSITION_FRAME`; `image` is `new`, already rendered.
    #[allow(clippy::too_many_arguments)]
    fn dissolve(
        &mut self,
        old: Grid,
        new: Grid,
        image: Arc<RenderImage>,
        scale: f32,
        key: Key,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let colours = self.look.colours.clone();
        let cell = cell_px(self.look.wallpaper.cell, scale);
        let (width, height, _) = key;

        self.transition = Some(cx.spawn_in(window, async move |this, cx| {
            let frames = cx
                .background_executor()
                .spawn({
                    let new = new.clone();
                    async move {
                        let mut frames = wallpaper::transition(&old, &new, TRANSITION_STEPS);
                        // The last frame is `new`, which is already rendered.
                        frames.pop();
                        frames
                    }
                })
                .await;
            for frame in frames {
                cx.background_executor().timer(TRANSITION_FRAME).await;
                let colours = colours.clone();
                let (frame, image) = cx
                    .background_executor()
                    .spawn(async move {
                        let pixels = wallpaper::pixels(&frame, cell, width, height, &colours);
                        (
                            frame,
                            Arc::new(RenderImage::new([image::Frame::new(pixels)])),
                        )
                    })
                    .await;
                if this
                    .update_in(cx, |this, window, cx| {
                        this.set_frame(frame, image, window, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }

            cx.background_executor().timer(TRANSITION_FRAME).await;
            this.update_in(cx, |this, window, cx| {
                this.set_frame(new, image, window, cx);
                this.start_drift(key, scale, window, cx);
            })
            .ok();
        }));
    }

    /// Moves a generated wallpaper. Photos and `drift = 0` stay still. A
    /// step is skipped while a render for a new size is under way, and the
    /// next waits for the previous frame, so frames never queue up.
    fn start_drift(&mut self, key: Key, scale: f32, window: &Window, cx: &mut Context<Self>) {
        self.drift = None;
        let look = self.look.clone();
        let settings = &look.wallpaper;
        if !matches!(settings.source, Source::Blobs | Source::Flow) || settings.drift <= 0.0 {
            return;
        }
        let interval = step_interval(settings.steps);
        let started = Instant::now();

        self.drift = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(until_next_step(started.elapsed(), interval))
                    .await;
                let Ok(idle) = this.update(cx, |this, _| this.can_drift(key)) else {
                    return;
                };
                if !idle {
                    continue;
                }

                let motion = Motion::at(
                    drift_minutes(started.elapsed()),
                    look.wallpaper.drift,
                    look.wallpaper.morph,
                );
                let (grid, image) = cx
                    .background_executor()
                    .spawn({
                        let look = look.clone();
                        async move { frame(&look, key, scale, motion) }
                    })
                    .await;
                let shown = this.update_in(cx, |this, window, cx| {
                    if this.can_drift(key) {
                        this.set_frame(grid, image, window, cx);
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
        }));
    }

    /// Whether a drift frame for `key` may be shown: it is what is on
    /// screen and no other render is under way.
    fn can_drift(&self, key: Key) -> bool {
        self.rendered == Some(key)
            && self
                .rendering
                .as_ref()
                .is_none_or(|(rendering, _)| *rendering == key)
    }
}

impl Render for Backdrop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let canvas = cx.global::<Settings>().config.theme.canvas;
        if self.look.wallpaper.source == Source::None {
            return div().size_full().bg(rgb(canvas));
        }

        let scale = window.scale_factor();
        let (width, height) = physical_size(window.viewport_size(), scale);
        let cell = cell_px(self.look.wallpaper.cell, scale);
        let key = (width, height, cell);

        if self.rendered == Some(key) {
            // Back to what is on screen: whatever is rendering is stale.
            self.rendering = None;
        } else if self.rendering.as_ref().map(|(wanted, _)| *wanted) != Some(key)
            && width >= cell
            && height >= cell
        {
            self.render_in_background(key, scale, window, cx);
        }

        // The image has the window's physical size and `RenderImage` is laid
        // out at scale 1.0, so stretching it over the logical size maps one
        // image pixel to one device pixel.
        div()
            .size_full()
            .bg(rgb(canvas))
            .children(self.image.clone().map(|image| {
                img(ImageSource::Render(image))
                    .size_full()
                    .object_fit(ObjectFit::Fill)
            }))
    }
}

/// One wallpaper frame: the dithered cells and their pixels, ready for gpui.
fn frame(look: &Look, key: Key, scale: f32, motion: Motion) -> (Grid, Arc<RenderImage>) {
    let (grid, pixels) = generate(look, key, scale, motion);
    (
        grid,
        Arc::new(RenderImage::new([image::Frame::new(pixels)])),
    )
}

/// Renders one wallpaper: the dithered cells and their pixels (BGRA).
fn generate(look: &Look, key: Key, scale: f32, motion: Motion) -> (Grid, image::RgbaImage) {
    let settings = &look.wallpaper;
    let (width, height, _) = key;
    let cell = cell_px(settings.cell, scale);
    let (cols, rows) = wallpaper::grid_size(width, height, cell);

    let photos = (settings.source == Source::Photos)
        .then(|| photo_field(settings, look.seed, cols, rows))
        .and_then(|field| {
            field
                .map_err(|why| eprintln!("lichen: wallpaper: {why}; using flow lines instead"))
                .ok()
        });
    let mut field = photos.unwrap_or_else(|| match settings.source {
        Source::Blobs => wallpaper::blobs(look.seed, cols, rows, settings.scale, motion),
        _ => wallpaper::flow(look.seed, cols, rows, settings.scale, motion),
    });

    wallpaper::tone(&mut field, settings.brightness, settings.contrast);
    let grid = wallpaper::dither(&field, cols, rows, look.colours.len());
    let pixels = wallpaper::pixels(&grid, cell, width, height, &look.colours);
    (grid, pixels)
}

/// The field for a photo picked by `seed` from the configured directory.
fn photo_field(
    settings: &Wallpaper,
    seed: u64,
    cols: usize,
    rows: usize,
) -> Result<Vec<f32>, String> {
    let directory = settings
        .directory
        .as_ref()
        .ok_or("no directory is set for the photos source")?;
    let photos = wallpaper::photos_in(directory);
    let count = u64::try_from(photos.len()).unwrap_or(u64::MAX);
    let path = usize::try_from(seed % count.max(1))
        .ok()
        .and_then(|index| photos.get(index))
        .ok_or_else(|| format!("no pictures in {}", directory.display()))?;
    let picture =
        wallpaper::load_picture(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(wallpaper::photo(&picture, cols, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, size};

    #[test]
    fn physical_size_rounds() {
        assert_eq!(physical_size(size(px(1920.), px(1080.)), 1.0), (1920, 1080));
        assert_eq!(physical_size(size(px(1280.), px(800.)), 1.5), (1920, 1200));
        assert_eq!(physical_size(size(px(-1.), px(0.)), 2.0), (0, 0));
    }

    #[test]
    fn cells_scale_and_never_vanish() {
        assert_eq!(cell_px(4, 1.0), 4);
        assert_eq!(cell_px(4, 1.5), 6);
        assert_eq!(cell_px(1, 0.25), 1);
    }

    #[test]
    fn drift_steps_land_on_the_grid() {
        let interval = step_interval(6);
        assert_eq!(interval, Duration::from_millis(166));
        assert_eq!(until_next_step(Duration::ZERO, interval), interval);
        assert_eq!(
            until_next_step(Duration::from_millis(200), interval),
            Duration::from_millis(132)
        );
        assert_eq!(step_interval(0), Duration::from_secs(1));
    }

    #[test]
    fn drift_clock_wraps() {
        assert!((drift_minutes(Duration::from_secs(90)) - 1.5).abs() < 1e-6);
        assert!(drift_minutes(DRIFT_WRAP).abs() < 1e-6);
    }

    #[test]
    fn palettes_follow_the_theme() {
        let theme = Theme::default();
        assert_eq!(
            palette(Palette::Duotone, &theme),
            [theme.canvas, theme.accent]
        );
        assert_eq!(palette(Palette::Ramp, &theme), theme.ramp);
    }

    #[test]
    fn generates_a_frame_of_the_right_size() {
        let look = Look {
            wallpaper: Wallpaper::default(),
            colours: palette(Palette::Duotone, &Theme::default()),
            seed: 9005,
        };
        let (grid, pixels) = generate(&look, (130, 70, 4), 1.0, Motion::STILL);
        assert_eq!((grid.cols, grid.rows), (33, 18));
        assert_eq!((pixels.width(), pixels.height()), (130, 70));
    }
}
