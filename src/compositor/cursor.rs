//! Cursor images from XCursor themes, for the cursors the compositor draws
//! itself: over canoe's own surfaces, during moves and resizes, and where no
//! client set one.

use std::collections::HashMap;
use std::time::Duration;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Transform;
use xcursor::parser::{parse_xcursor, Image};

mod bitmap;
mod builtin;
mod win3x;

pub use builtin::BuiltinCursors;

/// One frame of a cursor, at a given scale.
#[derive(Clone)]
pub struct CursorFrame {
    pub buffer: MemoryRenderBuffer,
    /// In pixels of the buffer.
    pub hotspot: (i32, i32),
    /// Buffer size in pixels.
    pub size: (i32, i32),
    pub delay: Duration,
}

impl CursorFrame {
    /// A frame showing `image`.
    fn new(image: &CursorImage) -> Self {
        let size = widen(image.size);
        let buffer = MemoryRenderBuffer::from_slice(
            &image.pixels,
            Fourcc::Argb8888,
            size,
            1,
            Transform::Normal,
            None,
        );
        Self {
            buffer,
            hotspot: widen(image.hotspot),
            size,
            delay: image.delay,
        }
    }
}

/// `(x, y)` in the wider type [`CursorFrame`] keeps.
fn widen((x, y): (u16, u16)) -> (i32, i32) {
    (x.into(), y.into())
}

/// One image of a cursor, or of one frame of its animation.
pub struct CursorImage {
    /// Premultiplied ARGB words in little endian, so their bytes run B, G,
    /// R, A, as in Xcursor files, in X11 and in ARGB8888 buffers.
    pub pixels: Vec<u8>,
    pub size: (u16, u16),
    pub hotspot: (u16, u16),
    /// How long the frame shows, for an animated cursor.
    pub delay: Duration,
}

impl From<Image> for CursorImage {
    fn from(image: Image) -> Self {
        Self {
            // Despite its name, pixels_rgba holds the bytes in the order of
            // the file, which is the order a CursorImage has them in.
            pixels: image.pixels_rgba,
            size: (image.width as u16, image.height as u16),
            hotspot: (image.xhot as u16, image.yhot as u16),
            delay: Duration::from_millis(image.delay.into()),
        }
    }
}

pub struct CursorTheme {
    name: String,
    size: u32,
    /// Where the theme's cursors come from.
    source: Source,
    /// The set drawn for any cursor the theme has none for.
    fallback: BuiltinCursors,
    /// Frames per buffer scale and cursor name. Keyed by name last, so a
    /// lookup by `&str` needs no `String`.
    cache: HashMap<u32, HashMap<String, Vec<CursorFrame>>>,
}

impl CursorTheme {
    pub fn new(name: &str, size: u32) -> Self {
        Self {
            name: name.to_string(),
            size: size.max(1),
            source: Source::new(name),
            fallback: BuiltinCursors::Win3x,
            cache: HashMap::new(),
        }
    }

    pub fn set_theme(&mut self, name: &str, size: u32) {
        if self.name != name || self.size != size {
            if self.name != name {
                self.source = Source::new(name);
            }
            self.name = name.to_string();
            self.size = size.max(1);
            self.cache.clear();
        }
    }

    /// Logical cursor size.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// The theme's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The frame of cursor `name` to show `elapsed` into its animation, drawn
    /// for an output of integer scale `scale`.
    pub fn frame(&mut self, name: &str, scale: u32, elapsed: Duration) -> Option<CursorFrame> {
        let scale = scale.max(1);
        let cached = self
            .cache
            .get(&scale)
            .is_some_and(|by_name| by_name.contains_key(name));
        if !cached {
            let frames = self.load(name, scale);
            self.cache
                .entry(scale)
                .or_default()
                .insert(name.to_string(), frames);
        }
        let frames = self.cache.get(&scale)?.get(name)?;
        if frames.is_empty() {
            return None;
        }
        let total: Duration = frames.iter().map(|f| f.delay).sum();
        if total.is_zero() || frames.len() == 1 {
            return frames.first().cloned();
        }
        let mut t = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
        for frame in frames {
            if t < frame.delay {
                return Some(frame.clone());
            }
            t -= frame.delay;
        }
        frames.first().cloned()
    }

    /// Cursor `name` at integer scale `scale`, one image per frame of its
    /// animation. Canoe's own cursor of that shape when the theme has none.
    pub fn images(&self, name: &str, scale: u32) -> Vec<CursorImage> {
        let target = self.size * scale.max(1);
        match &self.source {
            Source::Builtin(set) => vec![set.image(name, target)],
            Source::Xcursor(theme) => std::iter::once(name)
                .chain(fallback_names(name).iter().copied())
                .find_map(|candidate| theme_images(theme, candidate, target))
                .unwrap_or_else(|| vec![self.fallback.image(name, target)]),
        }
    }

    fn load(&self, name: &str, scale: u32) -> Vec<CursorFrame> {
        self.images(name, scale)
            .iter()
            .map(CursorFrame::new)
            .collect()
    }
}

/// Where a theme's cursors come from, found once for each theme rather than
/// for each cursor drawn.
enum Source {
    /// One of Canoe's own sets.
    Builtin(BuiltinCursors),
    /// An Xcursor theme, with its directories found and what it inherits
    /// read.
    Xcursor(xcursor::CursorTheme),
}

impl Source {
    fn new(theme: &str) -> Self {
        BuiltinCursors::from_theme(theme).map_or_else(
            || Source::Xcursor(xcursor::CursorTheme::load(theme)),
            Source::Builtin,
        )
    }
}

/// Older names cursor themes use for the CSS cursor names.
fn fallback_names(name: &str) -> &'static [&'static str] {
    match name {
        "default" => &["left_ptr", "arrow"],
        "pointer" => &["hand2", "hand1", "left_ptr"],
        "crosshair" => &["cross", "tcross", "left_ptr"],
        "n-resize" => &["top_side", "left_ptr"],
        "s-resize" => &["bottom_side", "left_ptr"],
        "e-resize" => &["right_side", "left_ptr"],
        "w-resize" => &["left_side", "left_ptr"],
        "ne-resize" => &["top_right_corner", "left_ptr"],
        "nw-resize" => &["top_left_corner", "left_ptr"],
        "se-resize" => &["bottom_right_corner", "left_ptr"],
        "sw-resize" => &["bottom_left_corner", "left_ptr"],
        "ew-resize" => &["sb_h_double_arrow", "left_ptr"],
        "ns-resize" => &["sb_v_double_arrow", "left_ptr"],
        "all-scroll" => &["fleur", "left_ptr"],
        "text" => &["xterm", "left_ptr"],
        "dnd-copy" => &["copy", "left_ptr"],
        "dnd-move" => &["grabbing", "closedhand", "left_ptr"],
        "dnd-ask" => &["context-menu", "left_ptr"],
        "dnd-no-drop" => &[
            "no-drop",
            "not-allowed",
            "forbidden",
            "crossed_circle",
            "left_ptr",
        ],
        _ => &["left_ptr", "default"],
    }
}

/// The images of cursor `name` in `theme`, at the size closest to
/// `target`. None if the theme has no such cursor.
fn theme_images(theme: &xcursor::CursorTheme, name: &str, target: u32) -> Option<Vec<CursorImage>> {
    let data = std::fs::read(theme.load_icon(name)?).ok()?;
    let images = parse_xcursor(&data)?;
    let nearest = images
        .iter()
        .min_by_key(|image| (image.size as i32 - target as i32).abs())
        .map(|image| (image.width, image.height))?;
    let frames = images
        .into_iter()
        .filter(|image| (image.width, image.height) == nearest)
        .map(CursorImage::from)
        .collect();
    Some(frames)
}
