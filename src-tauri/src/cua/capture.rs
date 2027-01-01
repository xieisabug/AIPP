//! WGC and D3D stay on a dedicated MTA. High-quality area-averaged downsampling
//! preserves UI text sharpness, and JPEG/Base64 encoding is deferred until upload.
#[cfg(test)]
use super::source::Bounds;
use super::source::{CaptureState, Source};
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
use std::{
    sync::Arc,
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

pub use super::frame::*;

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
            return Err(windows_core::Error::from_thread());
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
        let device = device.ok_or_else(windows_core::Error::from_thread)?;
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
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture()?;
        Ok(Self {
            pool,
            session,
            device,
            context: context.ok_or_else(windows_core::Error::from_thread)?,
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
            return Err(windows_core::Error::from_thread());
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
        let memory = self.staging.as_ref().ok_or_else(windows_core::Error::from_thread)?;
        self.context.CopyResource(memory, &texture);
        let mut data = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(memory, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
        if data.pData.is_null() || data.RowPitch < desc.Width * 4 {
            self.context.Unmap(memory, 0);
            return Err(windows_core::Error::from_thread());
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

        let mut rgb = image::RgbImage::new(map.width as u32, map.height as u32);
        let base_ptr = data.pData.cast::<u8>();
        let pitch = data.RowPitch as usize;
        // Each tile owns only its own pixels. WGC rows include padding and use BGRA.
        for (y, row) in rgb.as_flat_samples_mut().samples.chunks_exact_mut(map.width as usize * 3).enumerate() {
            let sy = crop_y as usize + y * crop_h as usize / map.height as usize;
            let start = base_ptr.add(sy * pitch + crop_x as usize * 4);
            let source = std::slice::from_raw_parts(start, crop_w as usize * 4);
            if crop_w == map.width {
                for (pixel, bgra) in row.chunks_exact_mut(3).zip(source.chunks_exact(4)) {
                    pixel.copy_from_slice(&[bgra[2], bgra[1], bgra[0]]);
                }
            } else {
                for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                    let i = (x * crop_w as usize / map.width as usize) * 4;
                    pixel.copy_from_slice(&[source[i + 2], source[i + 1], source[i]]);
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
        let sampled = Instant::now();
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
        self.picture = Some((rgb, sampled));
        Ok(true)
    }
}

// Only copy the selected rectangles. Never capture the enclosing desktop.
fn paint_tile(out: &mut image::RgbImage, rgb: &image::RgbImage, map: Transform) {
    let stride = out.width() as usize * 3;
    let row_bytes = map.width as usize * 3;
    for (y, row) in rgb.as_raw().chunks_exact(row_bytes).enumerate() {
        let first = (y + map.top as usize) * stride + map.left as usize * 3;
        out.as_flat_samples_mut().samples[first..first + row_bytes].copy_from_slice(row);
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
            let reason = super::protection::PASSWORD_FOCUS;
            if paused_reason != Some(reason) {
                paused_reason = Some(reason);
                let _ = tx.send_replace(Ok(CaptureUpdate::Paused(reason)));
            }
            std::thread::sleep(Duration::from_millis(120));
            continue;
        }
        let resumed = paused_reason.take().is_some();
        let map = Transform::new(bounds)?;
        if resumed || previous != Some(bounds) {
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
        if changed {
            let mut rgb = image::RgbImage::new(map.width as u32, map.height as u32);
            let mut complete = !tiles.is_empty();
            for tile in &tiles {
                let Some((picture, _)) = &tile.picture else {
                    complete = false;
                    break;
                };
                paint_tile(&mut rgb, picture, tile.map);
            }
            if complete && !cancel.is_cancelled() && !uia.as_ref().is_some_and(is_password_focused) {
                let mut picture = Frame::from_pixels(rgb, map, Instant::now());
                picture.samples = tiles.iter().filter_map(|tile| {
                    tile.picture.as_ref().map(|(_, at)| (tile.map.bounds, *at))
                }).collect();
                let frame = Arc::new(picture);
                let _ = tx.send_replace(Ok(CaptureUpdate::Frame(frame)));
            }
        }
        std::thread::sleep(Duration::from_millis(65));
    }
    Ok(())
}
