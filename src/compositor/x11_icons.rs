//! The icons X11 programs set for their windows, shown on the desktop
//! icons of minimized ones: `_NET_WM_ICON`, or else the `icon_pixmap` of
//! `WM_HINTS`, with its `icon_mask`.
//!
//! Smithay's window manager reads neither, so canoe asks Xwayland through a
//! connection of its own, on threads of their own, so a busy Xwayland
//! doesn't hold up the compositor: one reads the icons of the windows it is
//! asked to watch, the other waits for them to change.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{mpsc, Arc};

use resvg::tiny_skia::{ColorU8, Pixmap, PremultipliedColorU8};
use smithay::reexports::calloop::channel::{self, Event};
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::x11rb::connection::Connection;
use smithay::reexports::x11rb::properties::WmHints;
use smithay::reexports::x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, ImageFormat, ImageOrder,
    Pixmap as XPixmap, Setup, VisualClass,
};
use smithay::reexports::x11rb::protocol::Event as XEvent;
use smithay::reexports::x11rb::rust_connection::RustConnection;

use super::State;
use crate::canoe::ClientIcon;

/// Images larger than this many pixels across are left out, as a client
/// wouldn't mean them as an icon.
const MAX_EDGE: u32 = 1024;

enum Request {
    /// Read the window's icon now and whenever it changes.
    Watch(u32),
    /// One of the window's icon properties changed.
    Changed(u32),
    /// The window is no longer managed.
    Forget(u32),
}

/// Reads the icons of X11 windows and hands them to
/// `State::x11_icon_read`.
pub struct IconReader {
    sender: mpsc::Sender<Request>,
}

impl IconReader {
    pub fn start(display_number: u32, handle: &LoopHandle<'static, State>) -> Option<Self> {
        let (icons, icons_read) = channel::channel::<(u32, Option<ClientIcon>)>();
        let inserted = handle.insert_source(icons_read, |event, _, state| {
            if let Event::Msg((window, icon)) = event {
                state.x11_icon_read(window, icon);
            }
        });
        if let Err(err) = inserted {
            eprintln!("canoe: failed to read X11 window icons: {err}");
            return None;
        }
        let (sender, requests) = mpsc::channel();
        let changes = sender.clone();
        let spawned = std::thread::Builder::new()
            .name("xwayland-icons".into())
            .spawn(move || {
                let conn = match RustConnection::connect(Some(&format!(":{display_number}"))) {
                    Ok((conn, _)) => Arc::new(conn),
                    Err(err) => {
                        eprintln!("canoe: failed to read X11 window icons: {err}");
                        return;
                    }
                };
                let Ok(net_wm_icon) = intern(&conn, "_NET_WM_ICON") else {
                    return;
                };
                let watcher = conn.clone();
                let spawned = std::thread::Builder::new()
                    .name("xwayland-icon-changes".into())
                    .spawn(move || watch_changes(&watcher, net_wm_icon, &changes));
                if let Err(err) = spawned {
                    eprintln!("canoe: failed to read X11 window icons: {err}");
                    return;
                }
                read_icons(&conn, net_wm_icon, &requests, &icons);
            });
        match spawned {
            Ok(_) => Some(Self { sender }),
            Err(err) => {
                eprintln!("canoe: failed to read X11 window icons: {err}");
                None
            }
        }
    }

    /// Read the icon of X11 window `window` now and whenever it changes.
    pub fn watch(&self, window: u32) {
        let _ = self.sender.send(Request::Watch(window));
    }

    /// Stop reading the icon of X11 window `window`.
    pub fn forget(&self, window: u32) {
        let _ = self.sender.send(Request::Forget(window));
    }
}

fn intern(conn: &RustConnection, name: &str) -> Result<Atom, Box<dyn std::error::Error>> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

/// Until the compositor lets go, read the icons of the windows asked for,
/// and send those that differ from what was sent last.
fn read_icons(
    conn: &RustConnection,
    net_wm_icon: Atom,
    requests: &mpsc::Receiver<Request>,
    icons: &channel::Sender<(u32, Option<ClientIcon>)>,
) {
    // A hash of what each watched window's icon was read from.
    let mut sent: HashMap<u32, u64> = HashMap::new();
    while let Ok(request) = requests.recv() {
        let mut windows: Vec<u32> = Vec::new();
        for request in std::iter::once(request).chain(requests.try_iter()) {
            match request {
                Request::Watch(window) => {
                    let mask =
                        ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                    let _ = conn.change_window_attributes(window, &mask);
                    // Its window is new, without an icon yet.
                    sent.remove(&window);
                    windows.push(window);
                }
                Request::Changed(window) if sent.contains_key(&window) => windows.push(window),
                Request::Changed(_) => {}
                Request::Forget(window) => {
                    sent.remove(&window);
                    windows.retain(|&w| w != window);
                }
            }
        }
        windows.sort_unstable();
        windows.dedup();
        for window in windows {
            let source = read_icon_source(conn, net_wm_icon, window);
            let mut hasher = DefaultHasher::new();
            source.hash(&mut hasher);
            let hash = hasher.finish();
            if sent.insert(window, hash) == Some(hash) {
                continue;
            }
            if icons.send((window, source.into_icon())).is_err() {
                return;
            }
        }
    }
}

/// Tell `read_icons` about icon properties that changed, until Xwayland
/// goes away.
fn watch_changes(conn: &RustConnection, net_wm_icon: Atom, changes: &mpsc::Sender<Request>) {
    while let Ok(event) = conn.wait_for_event() {
        if let XEvent::PropertyNotify(event) = event {
            if (event.atom == net_wm_icon || event.atom == u32::from(AtomEnum::WM_HINTS))
                && changes.send(Request::Changed(event.window)).is_err()
            {
                return;
            }
        }
    }
}

/// What a window's icon is made from.
#[derive(Hash)]
enum IconSource {
    None,
    /// The `_NET_WM_ICON` property: width, height and that many ARGB
    /// pixels, for each image.
    NetWmIcon(Vec<u32>),
    /// The icon pixmap of `WM_HINTS`, with its mask.
    Pixmap(PixmapImage, Option<PixmapImage>),
}

impl IconSource {
    fn into_icon(self) -> Option<ClientIcon> {
        let images = match self {
            IconSource::None => Vec::new(),
            IconSource::NetWmIcon(data) => net_wm_icon_images(&data),
            IconSource::Pixmap(pixmap, mask) => {
                pixmap_icon(&pixmap, mask.as_ref()).into_iter().collect()
            }
        };
        ClientIcon::new(None, images.into_iter().filter_map(square).collect())
    }
}

fn read_icon_source(conn: &RustConnection, net_wm_icon: Atom, window: u32) -> IconSource {
    let net = conn
        .get_property(
            false,
            window,
            net_wm_icon,
            AtomEnum::CARDINAL,
            0,
            u32::MAX / 4,
        )
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| Some(reply.value32()?.collect::<Vec<u32>>()))
        .filter(|data| !net_wm_icon_images(data).is_empty());
    if let Some(data) = net {
        return IconSource::NetWmIcon(data);
    }
    let Some(hints) = WmHints::get(conn, window)
        .ok()
        .and_then(|cookie| cookie.reply().ok().flatten())
    else {
        return IconSource::None;
    };
    let setup = conn.setup();
    let Some(pixmap) = hints
        .icon_pixmap
        .and_then(|pixmap| read_pixmap(conn, setup, pixmap))
    else {
        return IconSource::None;
    };
    let mask = hints
        .icon_mask
        .and_then(|mask| read_pixmap(conn, setup, mask))
        .filter(|mask| mask.depth == 1);
    IconSource::Pixmap(pixmap, mask)
}

/// The images of a `_NET_WM_ICON` property, up to the first that doesn't
/// fit in it.
fn net_wm_icon_images(data: &[u32]) -> Vec<Pixmap> {
    let mut images = Vec::new();
    let mut rest = data;
    while let [width, height, pixels @ ..] = rest {
        let Some(len) = (*width as usize)
            .checked_mul(*height as usize)
            .filter(|&len| len > 0 && len <= pixels.len())
        else {
            break;
        };
        if *width <= MAX_EDGE && *height <= MAX_EDGE {
            if let Some(mut image) = Pixmap::new(*width, *height) {
                for (to, &argb) in image.pixels_mut().iter_mut().zip(&pixels[..len]) {
                    let [a, r, g, b] = argb.to_be_bytes();
                    *to = ColorU8::from_rgba(r, g, b, a).premultiply();
                }
                images.push(image);
            }
        }
        rest = &pixels[len..];
    }
    images
}

/// The pixels of a pixmap, as `GetImage` gives them.
#[derive(Hash)]
struct PixmapImage {
    width: u32,
    height: u32,
    depth: u8,
    /// Bits per pixel and per scanline unit or pad.
    bits_per_pixel: u8,
    scanline_pad: u8,
    lsb_first: bool,
    bitmap_lsb_first: bool,
    /// For colors: the red, green and blue masks of a TrueColor visual of
    /// the pixmap's depth.
    masks: Option<(u32, u32, u32)>,
    data: Vec<u8>,
}

fn read_pixmap(conn: &RustConnection, setup: &Setup, pixmap: XPixmap) -> Option<PixmapImage> {
    let geometry = conn.get_geometry(pixmap).ok()?.reply().ok()?;
    let (width, height) = (geometry.width, geometry.height);
    if width == 0 || height == 0 || u32::from(width) > MAX_EDGE || u32::from(height) > MAX_EDGE {
        return None;
    }
    let depth = geometry.depth;
    let format = setup.pixmap_formats.iter().find(|f| f.depth == depth)?;
    let masks = if depth == 1 {
        None
    } else {
        let visual = setup
            .roots
            .iter()
            .flat_map(|screen| &screen.allowed_depths)
            .filter(|d| d.depth == depth)
            .flat_map(|d| &d.visuals)
            .find(|v| v.class == VisualClass::TRUE_COLOR)?;
        Some((visual.red_mask, visual.green_mask, visual.blue_mask))
    };
    let image = conn
        .get_image(ImageFormat::Z_PIXMAP, pixmap, 0, 0, width, height, u32::MAX)
        .ok()?
        .reply()
        .ok()?;
    Some(PixmapImage {
        width: width.into(),
        height: height.into(),
        depth,
        bits_per_pixel: format.bits_per_pixel,
        scanline_pad: format.scanline_pad,
        lsb_first: setup.image_byte_order == ImageOrder::LSB_FIRST,
        bitmap_lsb_first: setup.bitmap_format_bit_order == ImageOrder::LSB_FIRST,
        masks,
        data: image.data,
    })
}

impl PixmapImage {
    fn stride(&self) -> usize {
        let bits = self.width as usize * self.bits_per_pixel as usize;
        let pad = self.scanline_pad.max(8) as usize;
        bits.div_ceil(pad) * pad / 8
    }

    /// Whether pixel `x`, `y` of a bitmap is set.
    fn bit(&self, x: u32, y: u32) -> Option<bool> {
        let row = self.data.get(y as usize * self.stride()..)?;
        // Scanline units are as wide as the pad, their bytes in image byte
        // order and their bits in bitmap bit order.
        let unit = self.scanline_pad.max(8) as usize;
        let (x, unit_bytes) = (x as usize, unit / 8);
        let in_unit = x % unit;
        let bit = if self.bitmap_lsb_first {
            in_unit
        } else {
            unit - 1 - in_unit
        };
        let byte = if self.lsb_first {
            bit / 8
        } else {
            unit_bytes - 1 - bit / 8
        };
        let value = row.get(x / unit * unit_bytes + byte)?;
        Some(value >> (bit % 8) & 1 == 1)
    }

    /// The value of pixel `x`, `y` of a pixmap of 32 bits per pixel.
    fn pixel(&self, x: u32, y: u32) -> Option<u32> {
        let at = y as usize * self.stride() + x as usize * 4;
        let bytes: [u8; 4] = self.data.get(at..at + 4)?.try_into().ok()?;
        Some(if self.lsb_first {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }
}

/// An icon pixmap as an image: a bitmap is black on white, as window
/// managers draw them by default, where `mask` is set, if there is one.
fn pixmap_icon(pixmap: &PixmapImage, mask: Option<&PixmapImage>) -> Option<Pixmap> {
    if pixmap.depth != 1 && pixmap.bits_per_pixel != 32 {
        return None;
    }
    let mut image = Pixmap::new(pixmap.width, pixmap.height)?;
    let width = pixmap.width;
    for (i, to) in image.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i as u32 % width, i as u32 / width);
        let shown = mask
            .is_none_or(|mask| x < mask.width && y < mask.height && mask.bit(x, y) == Some(true));
        if !shown {
            *to = PremultipliedColorU8::TRANSPARENT;
            continue;
        }
        *to = match pixmap.masks {
            None => {
                let v = if pixmap.bit(x, y)? { 0 } else { 255 };
                ColorU8::from_rgba(v, v, v, 255).premultiply()
            }
            Some((red, green, blue)) => {
                let value = pixmap.pixel(x, y)?;
                let channel = |mask: u32| {
                    let bits = (value & mask) >> mask.trailing_zeros();
                    let max = mask >> mask.trailing_zeros();
                    (bits * 255 / max.max(1)) as u8
                };
                let (r, g, b) = (channel(red), channel(green), channel(blue));
                // A depth 32 pixmap has premultiplied alpha in the bits
                // left over.
                let alpha = !(red | green | blue);
                if pixmap.depth == 32 && alpha != 0 {
                    let a = channel(alpha);
                    PremultipliedColorU8::from_rgba(r.min(a), g.min(a), b.min(a), a)?
                } else {
                    ColorU8::from_rgba(r, g, b, 255).premultiply()
                }
            }
        };
    }
    Some(image)
}

/// `image` in the middle of a square, as icons are drawn square.
fn square(image: Pixmap) -> Option<Pixmap> {
    let (width, height) = (image.width(), image.height());
    if width == height {
        return Some(image);
    }
    let edge = width.max(height);
    let mut square = Pixmap::new(edge, edge)?;
    square.draw_pixmap(
        ((edge - width) / 2) as i32,
        ((edge - height) / 2) as i32,
        image.as_ref(),
        &Default::default(),
        Default::default(),
        None,
    );
    Some(square)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(image: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let c = image.pixel(x, y).unwrap();
        (c.red(), c.green(), c.blue(), c.alpha())
    }

    #[test]
    fn net_wm_icon_has_several_images_and_premultiplies() {
        let data = [
            2,
            1,
            0xff_ff_00_00,
            0x80_ff_ff_ff, // 2x1
            1,
            1,
            0xff_00_00_ff, // 1x1
            4,
            4,
            0, // cut short
        ];
        let images = net_wm_icon_images(&data);
        assert_eq!(images.len(), 2);
        assert_eq!(rgba(&images[0], 0, 0), (255, 0, 0, 255));
        assert_eq!(rgba(&images[0], 1, 0), (128, 128, 128, 128));
        assert_eq!(rgba(&images[1], 0, 0), (0, 0, 255, 255));
        assert!(net_wm_icon_images(&[0, 0]).is_empty());
        assert!(net_wm_icon_images(&[1]).is_empty());
    }

    fn bitmap(width: u32, rows: &[u32], lsb_first: bool) -> PixmapImage {
        PixmapImage {
            width,
            height: rows.len() as u32,
            depth: 1,
            bits_per_pixel: 1,
            scanline_pad: 32,
            lsb_first,
            bitmap_lsb_first: lsb_first,
            masks: None,
            data: rows
                .iter()
                .flat_map(|row| {
                    if lsb_first {
                        row.to_le_bytes()
                    } else {
                        row.to_be_bytes()
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn bitmaps_are_black_on_white_where_masked() {
        for lsb_first in [true, false] {
            // Bit x of each row's unit is pixel x (LSB first) or pixel 31 - x.
            let at = |x: u32| if lsb_first { 1 << x } else { 1 << (31 - x) };
            let pixmap = bitmap(10, &[at(0) | at(9), 0], lsb_first);
            let mask = bitmap(10, &[!0, at(1)], lsb_first);
            let image = pixmap_icon(&pixmap, Some(&mask)).unwrap();
            assert_eq!(rgba(&image, 0, 0), (0, 0, 0, 255));
            assert_eq!(rgba(&image, 9, 0), (0, 0, 0, 255));
            assert_eq!(rgba(&image, 5, 0), (255, 255, 255, 255));
            assert_eq!(rgba(&image, 0, 1), (0, 0, 0, 0));
            assert_eq!(rgba(&image, 1, 1), (255, 255, 255, 255));
        }
    }

    #[test]
    fn color_pixmaps_use_the_visual_masks() {
        let pixmap = PixmapImage {
            width: 2,
            height: 1,
            depth: 24,
            bits_per_pixel: 32,
            scanline_pad: 32,
            lsb_first: true,
            bitmap_lsb_first: true,
            masks: Some((0xff0000, 0xff00, 0xff)),
            data: [0x00ff8000u32, 0x000000ff]
                .iter()
                .flat_map(|p| p.to_le_bytes())
                .collect(),
        };
        let image = pixmap_icon(&pixmap, None).unwrap();
        assert_eq!(rgba(&image, 0, 0), (255, 128, 0, 255));
        assert_eq!(rgba(&image, 1, 0), (0, 0, 255, 255));
    }

    #[test]
    fn icons_are_made_square() {
        let mut image = Pixmap::new(4, 2).unwrap();
        image.fill(resvg::tiny_skia::Color::BLACK);
        let image = square(image).unwrap();
        assert_eq!((image.width(), image.height()), (4, 4));
        assert_eq!(rgba(&image, 0, 0).3, 0);
        assert_eq!(rgba(&image, 0, 1).3, 255);
        assert_eq!(rgba(&image, 3, 2).3, 255);
        assert_eq!(rgba(&image, 3, 3).3, 0);
    }
}
