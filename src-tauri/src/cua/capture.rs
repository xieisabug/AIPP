//! WGC and D3D stay on a dedicated MTA. High-quality area-averaged downsampling
//! preserves UI text sharpness, and JPEG/Base64 encoding is deferred until upload.
use super::source::{Bounds, CaptureState, Source};
use ::windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::HMODULE,
        Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*, Dxgi::IDXGIDevice, Gdi::HMONITOR},
        System::{
            Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
            WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
                RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
            },
        },
        UI::Accessibility::{CUIAutomation, IUIAutomation},
    },
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use windows_core::Interface;

pub struct Apartment;
impl Apartment {
    pub fn open() -> Result<Self, String> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| "Windows 采集环境初始化失败")?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub fn automation() -> Result<IUIAutomation, String> {
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
        .map_err(|_| "无法启动 Windows 控件检查".into())
}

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
    fn tile(&self, bounds: Bounds) -> Result<Self, String> {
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
        let ix = (nx / 1000.0 * FRAME_W as f64).clamp(self.left as f64, (self.left + self.width) as f64 - 0.001);
        let iy = (ny / 1000.0 * FRAME_H as f64).clamp(self.top as f64, (self.top + self.height) as f64 - 0.001);
        let px = self.bounds.x + ((ix - self.left as f64) / self.width as f64 * self.bounds.width as f64).round() as i32;
        let py = self.bounds.y + ((iy - self.top as f64) / self.height as f64 * self.bounds.height as f64).round() as i32;
        Some([
            px.clamp(self.bounds.x, self.bounds.x + self.bounds.width - 1),
            py.clamp(self.bounds.y, self.bounds.y + self.bounds.height - 1),
        ])
    }

    /// Map MiniCPM-o native normalized [x, y, w, h] (0..1000 scale) to physical desktop pixels.
    pub fn norm_rect(&self, [nx, ny, nw, nh]: [f64; 4]) -> Option<[i32; 4]> {
        if !nx.is_finite() || !ny.is_finite() || !nw.is_finite() || !nh.is_finite() || nw <= 0.0 || nh <= 0.0 {
            return None;
        }
        let x0 = nx.clamp(0.0, 999.0);
        let y0 = ny.clamp(0.0, 999.0);
        let x1 = (nx + nw).clamp(x0 + 1.0, 1000.0);
        let y1 = (ny + nh).clamp(y0 + 1.0, 1000.0);
        let [l, t] = self.norm_point([x0, y0])?;
        let ix1 = (x1 / 1000.0 * FRAME_W as f64).clamp(self.left as f64, (self.left + self.width) as f64);
        let iy1 = (y1 / 1000.0 * FRAME_H as f64).clamp(self.top as f64, (self.top + self.height) as f64);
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
}

impl Frame {
    pub fn from_pixels(pixels: image::RgbImage, transform: Transform, sampled: Instant) -> Self {
        let signature = pixels.as_raw().chunks_exact(48).map(|p| p[1]).collect();
        Self {
            pixels: Some(Arc::new(pixels)),
            jpeg_cache: OnceLock::new(),
            transform,
            sampled,
            signature,
        }
    }

    pub fn from_jpeg(jpeg: String, transform: Transform, sampled: Instant, signature: Vec<u8>) -> Self {
        let cache = OnceLock::new();
        let _ = cache.set(jpeg);
        Self { pixels: None, jpeg_cache: cache, transform, sampled, signature }
    }

    /// Lazily encodes the 640×360 RGB image to Base64 JPEG once on first upload.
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

struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    staging_size: (u32, u32),
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

impl Capture {
    unsafe fn open(source: &Source) -> windows_core::Result<Self> {
        use windows_sys::Win32::System::LibraryLoader::{
            GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
        };
        let factory: IGraphicsCaptureItemInterop = windows_core::factory::<GraphicsCaptureItem, _>()?;
        // Keep the WGC system DLL pinned until process exit so late native callbacks never fault.
        let mut module = std::ptr::null_mut();
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            factory.vtable().CreateForWindow as *const u16,
            &mut module,
        ) == 0
        {
            return Err(windows_core::Error::from_win32());
        }
        let item: GraphicsCaptureItem = if source.window.is_some() {
            factory.CreateForWindow(source.hwnd())?
        } else {
            factory.CreateForMonitor(HMONITOR(source.handle as _))?
        };
        let mut device = None;
        let mut context = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device = device.ok_or_else(windows_core::Error::from_win32)?;
        let dxgi: IDXGIDevice = device.cast()?;
        let surface: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &surface,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture()?;
        Ok(Self {
            pool,
            session,
            device,
            context: context.ok_or_else(windows_core::Error::from_win32)?,
            staging: None,
            staging_size: (0, 0),
        })
    }

    unsafe fn copy(
        &mut self,
        frame: &Direct3D11CaptureFrame,
        map: Transform,
        is_window: bool,
    ) -> windows_core::Result<image::RgbImage> {
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let texture: ID3D11Texture2D = access.GetInterface()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Width == 0 || desc.Height == 0 {
            return Err(windows_core::Error::from_win32());
        }
        if self.staging.is_none() || self.staging_size != (desc.Width, desc.Height) {
            self.staging = None;
            let mut staging_desc = desc;
            staging_desc.Usage = D3D11_USAGE_STAGING;
            staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            staging_desc.BindFlags = 0;
            staging_desc.MiscFlags = 0;
            self.device.CreateTexture2D(&staging_desc, None, Some(&mut self.staging))?;
            self.staging_size = (desc.Width, desc.Height);
        }
        let memory = self.staging.as_ref().ok_or_else(windows_core::Error::from_win32)?;
        self.context.CopyResource(memory, &texture);
        let mut data = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(memory, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
        if data.pData.is_null() || data.RowPitch < desc.Width * 4 {
            self.context.Unmap(memory, 0);
            return Err(windows_core::Error::from_win32());
        }

        // Adapt gracefully when WGC texture size differs from DWM extended frame bounds
        // (e.g. invisible 7 px Windows drop-shadow border on left/right/bottom).
        let src_w = desc.Width as i32;
        let src_h = desc.Height as i32;
        let (crop_x, crop_y, crop_w, crop_h) = if is_window
            && src_w >= map.bounds.width
            && src_h >= map.bounds.height
            && (src_w - map.bounds.width) <= 32
            && (src_h - map.bounds.height) <= 32
        {
            ((src_w - map.bounds.width) / 2, 0, map.bounds.width, map.bounds.height)
        } else {
            (0, 0, src_w, src_h)
        };

        let mut rgb = image::RgbImage::new(FRAME_W as u32, FRAME_H as u32);
        let base_ptr = data.pData.cast::<u8>();
        let pitch = data.RowPitch as usize;
        // Fast area-averaged box downsample (up to 4×4 taps per output pixel)
        // keeps UI text and icons sharp without nearest-neighbor aliasing.
        for y in 0..map.height {
            let sy0 = crop_y + (y * crop_h / map.height);
            let sy1 = (crop_y + ((y + 1) * crop_h / map.height)).max(sy0 + 1).min(src_h);
            let step_y = ((sy1 - sy0) / 4).max(1);
            for x in 0..map.width {
                let sx0 = crop_x + (x * crop_w / map.width);
                let sx1 = (crop_x + ((x + 1) * crop_w / map.width)).max(sx0 + 1).min(src_w);
                let step_x = ((sx1 - sx0) / 4).max(1);
                let mut r = 0u32;
                let mut g = 0u32;
                let mut b = 0u32;
                let mut count = 0u32;
                let mut sy = sy0;
                while sy < sy1 {
                    let row_ptr = base_ptr.add(sy as usize * pitch);
                    let mut sx = sx0;
                    while sx < sx1 {
                        let px = row_ptr.add(sx as usize * 4);
                        b += *px as u32;
                        g += *px.add(1) as u32;
                        r += *px.add(2) as u32;
                        count += 1;
                        sx += step_x;
                    }
                    sy += step_y;
                }
                if count > 0 {
                    rgb.put_pixel(
                        (x + map.left) as u32,
                        (y + map.top) as u32,
                        image::Rgb([(r / count) as u8, (g / count) as u8, (b / count) as u8]),
                    );
                }
            }
        }
        self.context.Unmap(memory, 0);
        Ok(rgb)
    }
}

/// Non-fatal check: returns true only when Windows explicitly confirms a password control has focus.
fn is_password_focused(uia: &IUIAutomation) -> bool {
    unsafe {
        uia.GetFocusedElement()
            .and_then(|e| e.CurrentIsPassword())
            .is_ok_and(|b| b.as_bool())
    }
}

type Latest = Result<CaptureUpdate, String>;

pub fn start(
    source: Source,
    cancel: CancellationToken,
) -> Result<watch::Receiver<Latest>, String> {
    let (tx, rx) = watch::channel(Ok(CaptureUpdate::Waiting));
    std::thread::Builder::new()
        .name("cua-capture".into())
        .spawn(move || {
            if let Err(e) = run(&source, &cancel, &tx) {
                let _ = tx.send_replace(Err(e));
            }
        })
        .map_err(|_| "无法启动采集线程")?;
    Ok(rx)
}

struct Tile {
    device: Capture,
    map: Transform,
    picture: Option<(image::RgbImage, Instant)>,
    opened: Instant,
}

impl Tile {
    fn open(source: &Source, map: Transform) -> Result<Self, String> {
        let device = unsafe { Capture::open(source) }.map_err(|_| "Windows 无法采集所选范围")?;
        Ok(Self { device, map, picture: None, opened: Instant::now() })
    }

    fn poll(&mut self, source: &Source) -> Result<bool, String> {
        let mut latest = None;
        for _ in 0..3 {
            let Ok(next) = self.device.pool.TryGetNextFrame() else { break };
            latest = Some(next);
        }
        let Some(frame) = latest else {
            // WGC is event-driven: on a static screen, no new frame is normal.
            // Only retry opening if we never received even the very first frame after 3 s.
            if self.picture.is_none() && self.opened.elapsed() > Duration::from_secs(3) {
                *self = Self::open(source, self.map)?;
            }
            return Ok(false);
        };
        if self.picture.as_ref().is_some_and(|(_, at)| at.elapsed() < Duration::from_millis(160)) {
            let _ = frame.Close();
            return Ok(false);
        }
        let rgb = unsafe { self.device.copy(&frame, self.map, source.window.is_some()) };
        let _ = frame.Close();
        let Ok(rgb) = rgb else {
            // Skip a transient resize/device frame without killing the session.
            return Ok(false);
        };
        if source.window.is_some() && !rgb.as_raw().iter().any(|&v| v != 0) {
            // Wait for non-empty content instead of tearing down the whole session.
            return Ok(false);
        }
        self.picture = Some((rgb, Instant::now()));
        Ok(true)
    }
}

// Only copy the selected rectangles. Never capture the enclosing desktop.
fn paint_tile(out: &mut image::RgbImage, rgb: &image::RgbImage, map: Transform) {
    for y in map.top..map.top + map.height {
        let first = ((y * FRAME_W + map.left) * 3) as usize;
        let end = first + map.width as usize * 3;
        out.as_flat_samples_mut().samples[first..end].copy_from_slice(&rgb.as_raw()[first..end]);
    }
}

fn run(
    source: &Source,
    cancel: &CancellationToken,
    tx: &watch::Sender<Latest>,
) -> Result<(), String> {
    let _apartment = Apartment::open()?;
    let uia = automation().ok();
    let mut previous = None;
    let mut tiles: Vec<Tile> = vec![];
    let mut paused_reason: Option<&'static str> = None;
    while !cancel.is_cancelled() && !tx.is_closed() {
        let state = source.capture_state()?;
        let bounds = match state {
            CaptureState::Paused(reason) => {
                if paused_reason != Some(reason) {
                    paused_reason = Some(reason);
                    let _ = tx.send_replace(Ok(CaptureUpdate::Paused(reason)));
                }
                std::thread::sleep(Duration::from_millis(120));
                continue;
            }
            CaptureState::Ready(bounds) => bounds,
        };
        if uia.as_ref().is_some_and(is_password_focused) {
            let reason = "检测到密码输入框，已暂停共享画面";
            if paused_reason != Some(reason) {
                paused_reason = Some(reason);
                let _ = tx.send_replace(Ok(CaptureUpdate::Paused(reason)));
            }
            std::thread::sleep(Duration::from_millis(120));
            continue;
        }
        let resumed = paused_reason.take().is_some();
        let map = Transform::new(bounds)?;
        if previous != Some(bounds) {
            tiles.clear();
            for item in source.tiles() {
                let item_bounds = item.tile_bounds().unwrap_or(bounds);
                tiles.push(Tile::open(item, map.tile(item_bounds)?)?);
            }
            previous = Some(bounds);
        }
        let mut changed = false;
        for (tile, item) in tiles.iter_mut().zip(source.tiles()) {
            changed |= tile.poll(item)?;
        }
        if changed || resumed {
            let mut rgb = image::RgbImage::new(FRAME_W as u32, FRAME_H as u32);
            let mut complete = !tiles.is_empty();
            for tile in &tiles {
                let Some((picture, _)) = &tile.picture else {
                    complete = false;
                    break;
                };
                paint_tile(&mut rgb, picture, tile.map);
            }
            if complete && !cancel.is_cancelled() && !uia.as_ref().is_some_and(is_password_focused) {
                let frame = Arc::new(Frame::from_pixels(rgb, map, Instant::now()));
                let _ = tx.send_replace(Ok(CaptureUpdate::Frame(frame)));
            }
        }
        std::thread::sleep(Duration::from_millis(65));
    }
    Ok(())
}
