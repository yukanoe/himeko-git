//! A colour and a picture of the user's under the window's frame (Settings › Appearance): the
//! title bar, the repository list, the sidebar and the status bar, and faintly through the main
//! card (the history, the diffs, the local changes, the welcome screen).
//!
//! The picture is read and shrunk off the UI thread, at most [`MAX_SIDE`] pixels on its longer
//! side, so a large photo costs some 15 MB (and as much on the GPU) rather than its full size.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui_kit::{
    AnyElement, App, Global, Hsla, IntoElement as _, ObjectFit, RenderImage, Styled as _, StyledImage as _, div, img,
};

/// Settings key of the picture's path.
const PICTURE: &str = "background_picture";
/// Longest side the picture is kept at, in pixels.
const MAX_SIDE: u32 = 2560;

/// The colours offered (Default: none), as 0xRRGGBB.
pub const TINTS: [(&str, u32); 12] = [
    ("Gold", 0xC19C00),
    ("Orange", 0xCA5010),
    ("Brick", 0xA4262C),
    ("Rose", 0xE3008C),
    ("Purple", 0x881798),
    ("Iris", 0x8764B8),
    ("Blue", 0x0078D4),
    ("Sea", 0x038387),
    ("Mint", 0x00B294),
    ("Green", 0x107C10),
    ("Camouflage", 0x486860),
    ("Storm", 0x4C4A48),
];

/// How visible the picture can be, in percent.
pub const OPACITY_CHOICES: [(u8, &str); 4] = [(10, "10 %"), (20, "20 %"), (35, "35 %"), (50, "50 %")];
pub const DEFAULT_OPACITY: u8 = 20;

#[derive(Default)]
struct Backdrop {
    path: Option<PathBuf>,
    image: Option<Arc<RenderImage>>,
    /// Why the chosen picture could not be shown.
    error: Option<String>,
    /// Bumped by every choice, so a slow read of an older one is dropped.
    generation: u64,
}

impl Global for Backdrop {}

/// Reads the chosen picture, if any.
pub fn init(cx: &mut App) {
    cx.set_global(Backdrop::default());
    if let Some(path) = crate::settings::get(PICTURE).into_iter().next().map(PathBuf::from) {
        load(path, cx);
    }
}

/// How much the main card covers the colour and the picture, in percent: at first, and the range
/// offered (100: solid).
pub const DEFAULT_CARD_COVER: u8 = 72;
pub const CARD_COVER_RANGE: std::ops::RangeInclusive<u8> = 40..=100;

/// How blurred the picture is: label, and radius at [`MAX_SIDE`] (scaled with a smaller picture).
pub const BLUR_CHOICES: [(&str, u32); 3] = [("Off", 0), ("Light", 6), ("Strong", 18)];

/// A colour or a picture is showing: the main card lets it through (Settings › card cover).
pub fn active(cx: &App) -> bool {
    crate::prefs::get(cx).background_tint.is_some() || cx.global::<Backdrop>().image.is_some()
}

/// The chosen picture's path.
pub fn picture(cx: &App) -> Option<PathBuf> {
    cx.global::<Backdrop>().path.clone()
}

/// Why the chosen picture is not shown, if it is not.
pub fn error(cx: &App) -> Option<String> {
    cx.global::<Backdrop>().error.clone()
}

/// Reads the chosen picture again (its blur changed).
pub fn reload(cx: &mut App) {
    if let Some(path) = picture(cx) {
        load(path, cx);
    }
}

/// Chooses a picture (or none), saves the choice and redraws.
pub fn set_picture(path: Option<PathBuf>, cx: &mut App) {
    match &path {
        Some(p) => crate::settings::set(PICTURE, &[p.display().to_string()]),
        None => crate::settings::set(PICTURE, &[]),
    }
    match path {
        Some(path) => load(path, cx),
        None => {
            let state = cx.global_mut::<Backdrop>();
            state.generation += 1;
            let old = state.image.take();
            *state = Backdrop { generation: state.generation, ..Backdrop::default() };
            if let Some(old) = old {
                cx.drop_image(old, None);
            }
            cx.refresh_windows();
        }
    }
}

fn load(path: PathBuf, cx: &mut App) {
    let blur = BLUR_CHOICES.get(crate::prefs::get(cx).picture_blur as usize).map_or(0, |b| b.1);
    let generation = {
        let state = cx.global_mut::<Backdrop>();
        state.generation += 1;
        state.path = Some(path.clone());
        state.error = None;
        state.generation
    };
    let read = cx.background_executor().spawn({
        let path = path.clone();
        async move { decode(&path, blur) }
    });
    cx.spawn(async move |cx| {
        let result = read.await;
        cx.update(|cx| {
            let state = cx.global_mut::<Backdrop>();
            if state.generation != generation {
                return; // another picture was chosen meanwhile
            }
            let old = match result {
                Ok(image) => state.image.replace(Arc::new(image)),
                Err(e) => {
                    state.error = Some(format!("{e:#}"));
                    state.image.take()
                }
            };
            if let Some(old) = old {
                cx.drop_image(old, None);
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

/// The picture at `path`, shrunk to [`MAX_SIDE`] and in the BGRA order GPUI draws. Its full-size
/// pixels are read into memory mapped apart from malloc and unmapped at once: freed through
/// malloc, a photo's tens of MB would stay counted against the app.
fn decode(path: &Path, blur: u32) -> Result<RenderImage> {
    use image::ImageDecoder as _;
    let decoder = image::ImageReader::open(path)
        .with_context(|| format!("Cannot open {}", path.display()))?
        .with_guessed_format()?
        .into_decoder()
        .with_context(|| format!("Cannot read {} as a picture", path.display()))?;
    let (width, height) = decoder.dimensions();
    let channels = match decoder.color_type() {
        image::ColorType::L8 => 1,
        image::ColorType::La8 => 2,
        image::ColorType::Rgb8 => 3,
        image::ColorType::Rgba8 => 4,
        // 16-bit and float pictures are rare as backgrounds: read the usual way.
        _ => return decode_wide(path, blur),
    };
    let mut raw = Pixels::new(usize::try_from(decoder.total_bytes())?)?;
    decoder.read_image(raw.as_mut()).with_context(|| format!("Cannot read {} as a picture", path.display()))?;
    let (to_w, to_h) = fit(width, height);
    let mut bgra = shrink_to_bgra(raw.as_ref(), width, height, channels, to_w, to_h);
    drop(raw);
    blur_bgra(&mut bgra, to_w, to_h, blur)?;
    let frame = image::RgbaImage::from_raw(to_w, to_h, bgra).context("Cannot shrink the picture")?;
    Ok(RenderImage::new(vec![image::Frame::new(frame)]))
}

/// A picture of more than 8 bits a channel, through `image`'s own conversions.
fn decode_wide(path: &Path, blur: u32) -> Result<RenderImage> {
    let picture = image::ImageReader::open(path)?.with_guessed_format()?.decode()?;
    let (to_w, to_h) = fit(picture.width(), picture.height());
    let mut pixels = picture.thumbnail_exact(to_w, to_h).into_rgba8();
    for px in pixels.pixels_mut() {
        px.0.swap(0, 2);
    }
    blur_bgra(&mut pixels, to_w, to_h, blur)?;
    Ok(RenderImage::new(vec![image::Frame::new(pixels)]))
}

/// Blurs BGRA pixels in place: three box blurs each way, close to a Gaussian. `radius` is for a
/// picture [`MAX_SIDE`] wide and scaled to this one; 0 leaves it as it is. The scratch rows are
/// mapped apart from malloc, like the full-size pixels.
fn blur_bgra(pixels: &mut [u8], width: u32, height: u32, radius: u32) -> Result<()> {
    let longest = width.max(height);
    let radius = (radius as u64 * longest as u64 / MAX_SIDE as u64) as usize;
    if radius == 0 || width < 2 || height < 2 {
        return Ok(());
    }
    let (w, h) = (width as usize, height as usize);
    let mut scratch = Pixels::new(pixels.len())?;
    for _ in 0..3 {
        box_pass(pixels, scratch.as_mut(), w, 4, h, w * 4, radius); // along each row
        box_pass(scratch.as_ref(), pixels, h, w * 4, w, 4, radius); // down each column
    }
    Ok(())
}

/// One box blur from `src` into `dst` (same layout): `lines` lines `stride` bytes apart, each `len`
/// pixels `step` bytes apart. Edges repeat their last pixel.
fn box_pass(src: &[u8], dst: &mut [u8], len: usize, step: usize, lines: usize, stride: usize, radius: usize) {
    let r = radius.min(len - 1) as isize;
    let span = (2 * r + 1) as u32;
    for line in 0..lines {
        let base = line * stride;
        let at = |i: isize| base + (i.clamp(0, len as isize - 1) as usize) * step;
        let mut sum = [0u32; 4];
        for i in -r..=r {
            let p = at(i);
            for c in 0..4 {
                sum[c] += src[p + c] as u32;
            }
        }
        for i in 0..len as isize {
            let o = at(i);
            for c in 0..4 {
                dst[o + c] = (sum[c] / span) as u8;
            }
            let (add, sub) = (at(i + r + 1), at(i - r));
            for c in 0..4 {
                sum[c] = sum[c] + src[add + c] as u32 - src[sub + c] as u32;
            }
        }
    }
}

/// `width` × `height` brought within [`MAX_SIDE`], keeping its shape.
fn fit(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= MAX_SIDE {
        return (width.max(1), height.max(1));
    }
    let scale = |side: u32| ((side as u64 * MAX_SIDE as u64 / longest as u64) as u32).max(1);
    (scale(width), scale(height))
}

/// Averages each block of source pixels into one (a box filter), from 8-bit grey, grey and alpha,
/// RGB or RGBA into BGRA.
fn shrink_to_bgra(src: &[u8], width: u32, height: u32, channels: usize, to_w: u32, to_h: u32) -> Vec<u8> {
    let (w, h, tw, th) = (width as usize, height as usize, to_w as usize, to_h as usize);
    let mut out = vec![0u8; tw * th * 4];
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1).min(h));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1).min(w));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                let row = &src[(y * w + x0) * channels..(y * w + x1) * channels];
                for px in row.chunks_exact(channels) {
                    let (r, g, b, a) = match *px {
                        [l] => (l, l, l, 255),
                        [l, a] => (l, l, l, a),
                        [r, g, b] => (r, g, b, 255),
                        [r, g, b, a] => (r, g, b, a),
                        _ => unreachable!(),
                    };
                    sum[0] += b as u64;
                    sum[1] += g as u64;
                    sum[2] += r as u64;
                    sum[3] += a as u64;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            let at = (ty * tw + tx) * 4;
            for (c, total) in sum.iter().enumerate() {
                out[at + c] = (total / n) as u8;
            }
        }
    }
    out
}

/// Bytes mapped straight from the system (on Unix), so dropping them gives them back at once.
struct Pixels {
    #[cfg(unix)]
    ptr: *mut u8,
    #[cfg(unix)]
    len: usize,
    #[cfg(not(unix))]
    bytes: Vec<u8>,
}

impl Pixels {
    #[cfg(unix)]
    fn new(len: usize) -> Result<Self> {
        let len = len.max(1);
        // SAFETY: a fresh private anonymous mapping, owned by this value until it is dropped.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        anyhow::ensure!(ptr != libc::MAP_FAILED, "The picture is too large to read");
        Ok(Self { ptr: ptr.cast(), len })
    }

    #[cfg(not(unix))]
    fn new(len: usize) -> Result<Self> {
        Ok(Self { bytes: vec![0; len] })
    }
}

impl AsRef<[u8]> for Pixels {
    fn as_ref(&self) -> &[u8] {
        #[cfg(unix)]
        // SAFETY: `ptr` maps `len` readable bytes for as long as `self` lives.
        return unsafe { std::slice::from_raw_parts(self.ptr, self.len) };
        #[cfg(not(unix))]
        return &self.bytes;
    }
}

impl AsMut<[u8]> for Pixels {
    fn as_mut(&mut self) -> &mut [u8] {
        #[cfg(unix)]
        // SAFETY: as above, and `&mut self` makes this the only view.
        return unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) };
        #[cfg(not(unix))]
        return &mut self.bytes;
    }
}

#[cfg(unix)]
impl Drop for Pixels {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly the mapping made in `new`.
        unsafe {
            libc::munmap(self.ptr.cast(), self.len);
        }
    }
}

// SAFETY: `Pixels` owns its mapping alone, like a `Vec<u8>`.
unsafe impl Send for Pixels {}

/// The colour and the picture, as layers to put first in the frame (they cover it whole).
pub fn layers(cx: &App) -> Vec<AnyElement> {
    let prefs = crate::prefs::get(cx);
    let dark = gpui_kit::component::ActiveTheme::theme(cx).is_dark();
    let mut layers = Vec::new();
    if let Some(rgb) = prefs.background_tint {
        let mut tint: Hsla = gpui_kit::rgb(rgb).into();
        tint.a = if dark { 0.22 } else { 0.16 };
        layers.push(div().absolute().inset_0().bg(tint).into_any_element());
    }
    if let Some(image) = cx.global::<Backdrop>().image.clone() {
        layers.push(
            img(image)
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover)
                .opacity(prefs.picture_opacity as f32 / 100.)
                .into_any_element(),
        );
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_a_large_picture_and_swaps_to_bgra() {
        let dir = std::env::temp_dir().join(format!("himeko-backdrop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.png");
        image::RgbaImage::from_pixel(4000, 1000, image::Rgba([10, 20, 30, 255])).save(&path).unwrap();
        let shown = decode(&path, 0).unwrap();
        let size = shown.size(0);
        assert_eq!((size.width.0, size.height.0), (2560, 640));
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], &[30, 20, 10, 255]);
        assert!(decode(&dir.join("missing.png"), 0).is_err());
        // Grey, with each 2×2 block averaged.
        let grey = image::GrayImage::from_fn(5120, 2, |x, _| image::Luma([if x % 2 == 0 { 0 } else { 200 }]));
        let path = dir.join("grey.png");
        grey.save(&path).unwrap();
        let shown = decode(&path, 0).unwrap();
        assert_eq!((shown.size(0).width.0, shown.size(0).height.0), (2560, 1));
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], &[100, 100, 100, 255]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn blur_spreads_an_edge_and_keeps_flat_areas() {
        // Left half black, right half white, 2560 × 8.
        let (w, h) = (2560u32, 8u32);
        let mut px: Vec<u8> =
            (0..w * h).flat_map(|i| if i % w < w / 2 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let before = px.clone();
        blur_bgra(&mut px, w, h, 0).unwrap();
        assert_eq!(px, before);
        blur_bgra(&mut px, w, h, 6).unwrap();
        let at = |x: u32, y: u32| px[((y * w + x) * 4) as usize];
        assert_eq!((at(0, 0), at(w - 1, 7)), (0, 255)); // far from the edge: unchanged
        let mid = at(w / 2 - 1, 4);
        assert!(mid > 40 && mid < 215, "the edge is blurred: {mid}");
        assert_eq!(px[3], 255); // alpha stays
    }
}
