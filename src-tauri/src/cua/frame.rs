//! Shared physical-to-canvas mapping and immutable frame data.
use super::source::Bounds;
use std::{sync::{Arc, OnceLock}, time::Instant};
use base64::{engine::general_purpose::STANDARD, Engine};

pub const FRAME_W: i32 = 1280;
pub const FRAME_H: i32 = 720;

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
        if bounds.width < 16 || bounds.height < 16 || bounds.width > 16384 || bounds.height > 16384 {
            return Err("共享区域尺寸无效".into());
        }
        let k = (FRAME_W as f64 / bounds.width as f64).min(FRAME_H as f64 / bounds.height as f64);
        let width = (k * bounds.width as f64).round().max(1.) as i32;
        let height = (k * bounds.height as f64).round().max(1.) as i32;
        Ok(Self {
            bounds,
            width,
            height,
            left: (FRAME_W - width) / 2,
            top: (FRAME_H - height) / 2,
        })
    }

    // Project edges using the inverse of point(). A shared edge belongs
    // to exactly one monitor even when the desktop is not evenly divisible.
    pub(super) fn tile(&self, bounds: Bounds) -> Result<Self, String> {
        let project = |value: i32, origin: i32, extent: i32, pixels: i32| {
            ((value - origin) * pixels + extent - 1) / extent
        };
        let x = |v| project(v, self.bounds.x, self.bounds.width, self.width);
        let y = |v| project(v, self.bounds.y, self.bounds.height, self.height);
        let width = x(bounds.x + bounds.width) - x(bounds.x);
        let height = y(bounds.y + bounds.height) - y(bounds.y);
        if width <= 0
            || height <= 0
            || !self.bounds.contains(bounds.x, bounds.y)
            || !self.bounds.contains(bounds.x + bounds.width - 1, bounds.y + bounds.height - 1)
        {
            return Err("无法映射所选显示器".into());
        }
        Ok(Self { bounds, width, height, left: self.left + x(bounds.x), top: self.top + y(bounds.y) })
    }

    pub fn point(&self, [x, y]: [i32; 2]) -> Option<[i32; 2]> {
        if !(self.left..self.left + self.width).contains(&x)
            || !(self.top..self.top + self.height).contains(&y)
        {
            return None;
        }
        Some([
            self.bounds.x + (x - self.left) * self.bounds.width / self.width,
            self.bounds.y + (y - self.top) * self.bounds.height / self.height,
        ])
    }

    /// Map MiniCPM-o native normalized [0..1000, 0..1000] image coordinates to physical desktop pixels.
    pub fn norm_point(&self, [nx, ny]: [f64; 2]) -> Option<[i32; 2]> {
        if !nx.is_finite() || !ny.is_finite() || !(0.0..=1000.0).contains(&nx) || !(0.0..=1000.0).contains(&ny) {
            return None;
        }
        let ix = nx * FRAME_W as f64 / 1000.;
        let iy = ny * FRAME_H as f64 / 1000.;
        if ix < self.left as f64 || iy < self.top as f64
            || (ix >= (self.left + self.width) as f64 && nx != 1000.)
            || (iy >= (self.top + self.height) as f64 && ny != 1000.)
            || ix > (self.left + self.width) as f64 || iy > (self.top + self.height) as f64
        {
            return None;
        }
        let px = self.bounds.x + ((ix - self.left as f64) / self.width as f64 * self.bounds.width as f64).round() as i32;
        let py = self.bounds.y + ((iy - self.top as f64) / self.height as f64 * self.bounds.height as f64).round() as i32;
        Some([
            px.clamp(self.bounds.x, self.bounds.x + self.bounds.width - 1),
            py.clamp(self.bounds.y, self.bounds.y + self.bounds.height - 1),
        ])
    }

    pub fn normalized(&self, [x, y]: [i32; 2]) -> [i32; 2] {
        let b = self.bounds;
        let fx = self.left as f64 + (x - b.x) as f64 * self.width as f64 / b.width as f64;
        let fy = self.top as f64 + (y - b.y) as f64 * self.height as f64 / b.height as f64;
        [(fx * 1000. / FRAME_W as f64).round() as i32, (fy * 1000. / FRAME_H as f64).round() as i32]
    }

    /// Map MiniCPM-o native normalized [x, y, w, h] (0..1000 scale) to physical desktop pixels.
    pub fn norm_rect(&self, [nx, ny, nw, nh]: [f64; 4]) -> Option<[i32; 4]> {
        if !nx.is_finite() || !ny.is_finite() || !nw.is_finite() || !nh.is_finite() || nw <= 0.0 || nh <= 0.0 {
            return None;
        }
        let [l, t] = self.norm_point([nx, ny])?;
        let ix1 = (nx + nw).min(1000.) * FRAME_W as f64 / 1000.;
        let iy1 = (ny + nh).min(1000.) * FRAME_H as f64 / 1000.;
        if ix1 > (self.left + self.width) as f64 || iy1 > (self.top + self.height) as f64 {
            return None;
        }
        let r = self.bounds.x + ((ix1 - self.left as f64) / self.width as f64 * self.bounds.width as f64).round() as i32;
        let b = self.bounds.y + ((iy1 - self.top as f64) / self.height as f64 * self.bounds.height as f64).round() as i32;
        (r > l && b > t).then_some([l, t, r - l, b - t])
    }

    pub fn rect(&self, [x, y, w, h]: [i32; 4]) -> Option<[i32; 4]> {
        let [l, t] = self.point([x, y])?;
        if w <= 0
            || h <= 0
            || w > FRAME_W
            || h > FRAME_H
            || x + w > self.left + self.width
            || y + h > self.top + self.height
        {
            return None;
        }
        let r = self.bounds.x + (x + w - self.left) * self.bounds.width / self.width;
        let b = self.bounds.y + (y + h - self.top) * self.bounds.height / self.height;
        (r > l && b > t).then_some([l, t, r - l, b - t])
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
        let x = t.left + (point[0] - t.bounds.x) * t.width / t.bounds.width;
        let y = t.top + (point[1] - t.bounds.y) * t.height / t.bounds.height;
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

    /// Lazily encodes the 1280×720 RGB image to Base64 JPEG once on first upload.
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
