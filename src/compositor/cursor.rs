//! Cursor images from XCursor themes, for the cursors the compositor draws
//! itself: over canoe's own surfaces, during moves and resizes, and where no
//! client set one.

use std::collections::HashMap;
use std::io::Read;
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
    /// The set drawn for any cursor the theme has none for.
    fallback: BuiltinCursors,
    /// Frames per (cursor name, buffer scale).
    cache: HashMap<(String, u32), Vec<CursorFrame>>,
}

impl CursorTheme {
    pub fn new(name: &str, size: u32) -> Self {
        Self {
            name: name.to_string(),
            size: size.max(1),
            fallback: BuiltinCursors::Win3x,
            cache: HashMap::new(),
        }
    }

    pub fn set_theme(&mut self, name: &str, size: u32) {
        if self.name != name || self.size != size {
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
        let key = (name.to_string(), scale.max(1));
        if !self.cache.contains_key(&key) {
            let frames = self.load(name, scale.max(1));
            self.cache.insert(key.clone(), frames);
        }
        let frames = self.cache.get(&key)?;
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

    /// The theme's default cursor, as ARGB pixels with its size and hotspot,
    /// for programs drawing at integer scale `scale` (X11 programs, which
    /// draw their own cursors). Canoe's own arrow when the theme has none.
    pub fn default_image(&self, scale: u32) -> CursorImage {
        let target = self.size * scale.max(1);
        if let Some(set) = BuiltinCursors::from_theme(&self.name) {
            return set.image("default", target);
        }
        let theme = xcursor::CursorTheme::load(&self.name);
        ["default", "left_ptr"]
            .iter()
            .find_map(|name| {
                let data = std::fs::read(theme.load_icon(name)?).ok()?;
                let images = parse_xcursor(&data)?;
                images
                    .into_iter()
                    .min_by_key(|image| (image.size as i32 - target as i32).abs())
            })
            .map(CursorImage::from)
            .unwrap_or_else(|| self.fallback.image("default", target))
    }

    fn load(&self, name: &str, scale: u32) -> Vec<CursorFrame> {
        let target = self.size * scale;
        if let Some(set) = BuiltinCursors::from_theme(&self.name) {
            return vec![set.frame(name, target)];
        }
        let theme = xcursor::CursorTheme::load(&self.name);
        for candidate in std::iter::once(name).chain(fallback_names(name).iter().copied()) {
            let Some(path) = theme.load_icon(candidate) else {
                continue;
            };
            let mut data = Vec::new();
            let Ok(mut file) = std::fs::File::open(path) else {
                continue;
            };
            if file.read_to_end(&mut data).is_err() {
                continue;
            }
            let Some(images) = parse_xcursor(&data) else {
                continue;
            };
            let frames = pick_frames(images, target);
            if !frames.is_empty() {
                return frames;
            }
        }
        // No theme at all: draw Canoe's own cursor of that shape.
        vec![self.fallback.frame(name, target)]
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

/// The frames of the size closest to `target`.
fn pick_frames(images: Vec<Image>, target: u32) -> Vec<CursorFrame> {
    let Some(nearest) = images
        .iter()
        .min_by_key(|image| (image.size as i32 - target as i32).abs())
        .map(|image| (image.width, image.height))
    else {
        return Vec::new();
    };
    images
        .into_iter()
        .filter(|image| (image.width, image.height) == nearest)
        .map(CursorImage::from)
        .map(|image| CursorFrame::new(&image))
        .collect()
}
