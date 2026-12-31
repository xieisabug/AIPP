//! Shared physical-to-canvas mapping and immutable frame data.
use super::source::Bounds;
use std::{sync::{Arc, OnceLock}, time::Instant};
use base64::{engine::general_purpose::STANDARD, Engine};

// Multiple copies coexist during capture, composition and encoding. Check before allocating.
const FRAME_BYTES: i64 = 96 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub bounds: Bounds,
    pub width: i32,
    pub height: i32,
    pub left: i32,
    pub top: i32,
}

impl Transform {
    pub fn new(bounds: Bounds) -> Result<Self, String> {
        let Bounds { x, y, width, height } = bounds;
        if width <= 0 || height <= 0 || x.checked_add(width).is_none() || y.checked_add(height).is_none() {
            return Err("共享区域尺寸无效".into());
        }
        if width > u16::MAX as i32 || height > u16::MAX as i32
            || i64::from(width) * i64::from(height) * 3 > FRAME_BYTES {
            return Err("共享画面超过编码尺寸或内存预算，请缩小共享范围".into());
        }
        Ok(Self { bounds, width, height, left: 0, top: 0 })
    }

    pub(super) fn tile(&self, bounds: Bounds) -> Result<Self, String> {
        let mut tile = Self::new(bounds)?;
        if !self.bounds.contains(bounds.x, bounds.y)
            || !self.bounds.contains(bounds.x + bounds.width - 1, bounds.y + bounds.height - 1) {
            return Err("无法映射所选显示器".into());
        }
        tile.left = self.left + (bounds.x - self.bounds.x);
        tile.top = self.top + (bounds.y - self.bounds.y);
        Ok(tile)
    }

    pub fn point(&self, [x, y]: [i32; 2]) -> Option<[i32; 2]> {
        if !(self.left..self.left + self.width).contains(&x)
            || !(self.top..self.top + self.height).contains(&y) { return None; }
        Some([self.bounds.x + (x - self.left), self.bounds.y + (y - self.top)])
    }

    pub fn norm_point(&self, [nx, ny]: [f64; 2]) -> Option<[i32; 2]> {
        if !(0.0..=1000.0).contains(&nx) || !(0.0..=1000.0).contains(&ny) { return None; }
        let pixel = |n: f64, length: i32| ((n * length as f64 / 1000.).round() as i32).min(length - 1);
        Some([self.bounds.x + pixel(nx, self.width), self.bounds.y + pixel(ny, self.height)])
    }

    pub fn normalized(&self, [x, y]: [i32; 2]) -> [i32; 2] {
        let b = self.bounds;
        [((x - b.x) as f64 * 1000. / b.width as f64).round() as i32,
         ((y - b.y) as f64 * 1000. / b.height as f64).round() as i32]
    }

    pub fn norm_rect(&self, [nx, ny, nw, nh]: [f64; 4]) -> Option<[i32; 4]> {
        if !nw.is_finite() || !nh.is_finite() || nw <= 0. || nh <= 0. { return None; }
        let [l, t] = self.norm_point([nx, ny])?;
        let r = self.bounds.x + ((nx + nw).min(1000.) * self.width as f64 / 1000.).round() as i32;
        let b = self.bounds.y + ((ny + nh).min(1000.) * self.height as f64 / 1000.).round() as i32;
        (r > l && b > t).then_some([l, t, r - l, b - t])
    }

    pub fn rect(&self, [x, y, w, h]: [i32; 4]) -> Option<[i32; 4]> {
        let [l, t] = self.point([x, y])?;
        if w <= 0 || h <= 0 || x.checked_add(w)? > self.left + self.width
            || y.checked_add(h)? > self.top + self.height { return None; }
        Some([l, t, w, h])
    }
}

pub struct Frame {
    pixels: Option<Arc<image::RgbImage>>,
    jpeg_cache: OnceLock<String>,
    pub transform: Transform,
    pub sampled: Instant,
    pub signature: Vec<u8>,
    pub samples: Vec<(Bounds, Instant)>,
}

// Bilinear RGB downsampling for the planning image. Precompute source byte
// offsets and fixed-point weights once per axis instead of per channel.
fn planning_preview(pixels: &image::RgbImage, width: u32, height: u32) -> image::RgbImage {
    fn samples(input: u32, output: u32, stride: usize) -> Vec<(usize, usize, u32)> {
        let scale = input as f64 / output as f64;
        (0..output).map(|i| {
            let center = (i as f64 + 0.5) * scale - 0.5;
            let low = center as u32;
            let high = (low + 1).min(input - 1);
            let weight = ((center - low as f64) * 256.0).round() as u32;
            (low as usize * stride, high as usize * stride, weight)
        }).collect()
    }

    let rows = samples(pixels.height(), height, pixels.width() as usize * 3);
    let columns = samples(pixels.width(), width, 3);
    let rgb = pixels.as_raw();
    let mut preview = image::RgbImage::new(width, height);
    let bytes: &mut [u8] = &mut preview;
    for ((top, bottom, dy), row) in rows.into_iter().zip(bytes.chunks_exact_mut(width as usize * 3)) {
        for (&(left, right, dx), pixel) in columns.iter().zip(row.chunks_exact_mut(3)) {
            for channel in 0..3 {
                let a = left + channel;
                let b = right + channel;
                let upper = rgb[top + a] as u32 * (256 - dx) + rgb[top + b] as u32 * dx;
                let lower = rgb[bottom + a] as u32 * (256 - dx) + rgb[bottom + b] as u32 * dx;
                pixel[channel] = ((upper * (256 - dy) + lower * dy + 32768) >> 16) as u8;
            }
        }
    }
    preview
}

impl Frame {
    pub fn from_pixels(pixels: image::RgbImage, transform: Transform, sampled: Instant) -> Self {
        // Fast rejection only. same_image also compares all pixels when the sample matches.
        let signature = pixels.as_raw().chunks_exact(48).map(|p| p[1]).collect();
        Self {
            pixels: Some(Arc::new(pixels)),
            jpeg_cache: OnceLock::new(),
            transform,
            sampled,
            signature,
            samples: vec![(transform.bounds, sampled)],
        }
    }

    pub fn from_jpeg(jpeg: String, transform: Transform, sampled: Instant, signature: Vec<u8>) -> Self {
        let cache = OnceLock::new();
        let _ = cache.set(jpeg);
        Self { pixels: None, jpeg_cache: cache, transform, sampled, signature, samples: vec![(transform.bounds, sampled)] }
    }

    pub fn same_image(&self, other: &Self) -> bool {
        self.transform == other.transform && self.signature == other.signature && self.pixels == other.pixels
    }

    /// Planning may take seconds. A clock, caret or video elsewhere is not a
    /// reason to throw away a stable target. Coordinates are desktop pixels.
    pub fn stable_at(&self, newer: &Self, point: [i32; 2]) -> bool {
        let t = self.transform;
        if t != newer.transform || !t.bounds.contains(point[0], point[1]) { return false; }
        let x = t.left + (point[0] - t.bounds.x);
        let y = t.top + (point[1] - t.bounds.y);
        // Check both the hit area and the surrounding label. Ignore minor
        // compression noise and thin blinking carets, but not a replaced button.
        self.stable_patch(newer, x, y, 8, 8, 1, 12)
            && self.stable_patch(newer, x, y, 36, 18, 1, 5)
    }

    /// Completion and keyboard-only plans have no visual target. Reject scene
    /// changes, not individual animated pixels. Input still verifies focus.
    pub fn same_scene(&self, newer: &Self) -> bool {
        let t = self.transform;
        self.stable_patch(newer, t.left + t.width / 2, t.top + t.height / 2,
            t.width / 2, t.height / 2, 5, 20)
    }

    pub(super) fn motion_map(&self, newer: &Self) -> Option<u128> {
        let map = self.transform;
        if map != newer.transform || self.pixels.as_ref()?.dimensions() != newer.pixels.as_ref()?.dimensions() {
            return None;
        }
        let mut mask = 0u128;
        for index in 0..128 {
            let center_x = map.left + (2 * (index % 16) + 1) * map.width / 32;
            let center_y = map.top + (2 * (index / 16) + 1) * map.height / 16;
            if !self.stable_patch(newer, center_x, center_y, 16, 16, 8, 20) {
                mask |= 1u128 << index;
            }
        }
        Some(mask)
    }

    fn stable_patch(&self, newer: &Self, x: i32, y: i32, rx: i32, ry: i32, stride: usize, percent: usize) -> bool {
        let t = self.transform;
        if t != newer.transform { return false; }
        if std::ptr::eq(self, newer) { return true; }
        let (Some(a), Some(b)) = (&self.pixels, &newer.pixels) else {
            return self.same_image(newer);
        };
        if a.dimensions() != b.dimensions() { return false; }
        let mut changed = 0;
        let mut total = 0;
        for py in ((y - ry).max(t.top)..(y + ry + 1).min(t.top + t.height)).step_by(stride) {
            for px in ((x - rx).max(t.left)..(x + rx + 1).min(t.left + t.width)).step_by(stride) {
                let Some(old) = a.get_pixel_checked(px as u32, py as u32) else { return false };
                let new = b.get_pixel(px as u32, py as u32);
                if old.0.iter().zip(new.0).any(|(u, v)| u.abs_diff(v) > 24) { changed += 1; }
                total += 1;
            }
        }
        total > 0 && changed * 100 <= total * percent
    }

    pub fn after_at(&self, point: [i32; 2], sent: Instant) -> bool {
        self.samples.iter().any(|(area, at)| area.contains(point[0], point[1]) && *at > sent)
    }

    // Composite into a separate model input. Never mutate captured pixels used
    // for identity, scene stability, or for subsequent capture comparisons.
    pub(super) fn composite(&self, png: &str) -> Option<Self> {
        let mut rgb = self.pixels.as_deref()?.clone();
        let bytes = STANDARD.decode(png).ok()?;
        let reader = image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png);
        if reader.into_dimensions().ok()? != rgb.dimensions() { return None; }
        let layer = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.into_rgba8();
        let dest: &mut [u8] = &mut rgb;
        for (p, color) in dest.chunks_exact_mut(3).zip(layer.as_raw().chunks_exact(4)) {
            let alpha = color[3] as u32;
            if alpha == 0 { continue; }
            for i in 0..3 {
                p[i] = ((color[i] as u32 * alpha + p[i] as u32 * (255 - alpha) + 127) / 255) as u8;
            }
        }
        Some(Self::from_pixels(rgb, self.transform, self.sampled))
    }

    // Scale only the model input. Pixel stability, capture timestamps and
    // normalized desktop coordinates must still refer to the full frame.
    pub fn planning_jpeg(&self) -> Result<String, String> {
        let Some(pixels) = self.pixels.as_ref() else { return self.jpeg().map(str::to_owned) };
        let (width, height) = pixels.dimensions();
        let edge = width.max(height);
        if edge <= 1600 { return self.jpeg().map(str::to_owned); }
        let scaled = |value: u32| ((value * 1600 + edge / 2) / edge).max(1);
        let small = planning_preview(pixels, scaled(width), scaled(height));
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 82)
            .encode_image(&small).map_err(|_| "无法编码共享画面")?;
        Ok(STANDARD.encode(bytes))
    }

    /// Lazily encodes the native RGB image to Base64 JPEG once on first upload.
    pub fn jpeg(&self) -> Result<&str, String> {
        if let Some(cached) = self.jpeg_cache.get() {
            return Ok(cached.as_str());
        }
        let pixels = self.pixels.as_ref().ok_or("画面数据不可用")?;
        let mut bytes = Vec::with_capacity(32 * 1024);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88)
            .encode_image(pixels.as_ref())
            .map_err(|_| "无法编码共享画面")?;
        let encoded = STANDARD.encode(bytes);
        let _ = self.jpeg_cache.set(encoded);
        Ok(self.jpeg_cache.get().map(String::as_str).unwrap_or(""))
    }
}

#[derive(Clone)]
pub enum CaptureUpdate {
    Waiting,
    Frame(Arc<Frame>),
    Paused(&'static str),
}
