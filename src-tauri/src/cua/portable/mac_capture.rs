//! ScreenCaptureKit on macOS 14+, Quartz on older systems. Capture in
//! display points so Accessibility coordinates also work on Retina displays.
use super::super::Bounds;
use block2::RcBlock;
use core_graphics::{
    base::{kCGBitmapByteOrder32Big, kCGImageAlphaNoneSkipLast},
    color_space::CGColorSpace,
    context::CGContext,
    display::CGDisplay,
    geometry::{CGPoint, CGRect, CGSize},
    image::{CGImage, CGImageRef},
    window,
};
use foreign_types::ForeignTypeRef;
use image::RgbImage;
use objc2::{
    msg_send,
    rc::{autoreleasepool, Retained},
    runtime::{AnyClass, AnyObject, Bool},
};
use std::{
    sync::{mpsc, OnceLock},
    time::Duration,
};

pub fn geometry() -> Bounds {
    let rect = CGDisplay::main().bounds();
    Bounds {
        x: rect.origin.x as i32,
        y: rect.origin.y as i32,
        width: rect.size.width as i32,
        height: rect.size.height as i32,
    }
}

fn rgb(image: &CGImage, bounds: Bounds) -> RgbImage {
    let (w, h) = (bounds.width as usize, bounds.height as usize);
    let mut context = CGContext::create_bitmap_context(
        None,
        w,
        h,
        8,
        w * 4,
        &CGColorSpace::create_device_rgb(),
        kCGBitmapByteOrder32Big | kCGImageAlphaNoneSkipLast,
    );
    context.draw_image(CGRect::new(&CGPoint::new(0., 0.), &CGSize::new(w as f64, h as f64)), image);
    let mut result = RgbImage::new(w as u32, h as u32);
    for (pixel, rgba) in result.pixels_mut().zip(context.data().chunks_exact(4)) {
        pixel.0.copy_from_slice(&rgba[..3]);
    }
    result
}

// Only SCContentFilter instances are wrapped. The immutable filter is created
// on ScreenCaptureKit's callback queue and transferred once to our serial worker.
struct Filter(Retained<AnyObject>);
unsafe impl Send for Filter {}

struct Screenshot {
    manager: &'static AnyClass,
    filter: Filter,
    config: Retained<AnyObject>,
}

pub struct Display {
    pub id: u32,
    pub bounds: Bounds,
    screenshot: Option<Screenshot>,
    excluded: [u32; 2],
}

impl Display {
    pub fn open(bounds: Bounds, excluded: [u32; 2]) -> Result<Self, String> {
        if excluded.contains(&0) || excluded[0] == excluded[1] {
            return Err("无法确定要从共享画面排除的实时协助窗口".into());
        }
        static KIT: OnceLock<Option<libloading::Library>> = OnceLock::new();
        // Loading dynamically keeps the application launchable before macOS 12.3.
        KIT.get_or_init(|| unsafe {
            libloading::Library::new(
                "/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit",
            )
            .ok()
        });
        let id = CGDisplay::main().id;
        let screenshot = AnyClass::get(c"SCScreenshotManager")
            .map(|manager| autoreleasepool(|_| Screenshot::new(manager, id, bounds, excluded)))
            .transpose()?;
        Ok(Self { id, bounds, screenshot, excluded })
    }

    pub fn capture(&self) -> Result<RgbImage, String> {
        if CGDisplay::main().id != self.id || geometry() != self.bounds {
            return Err("主显示器已改变，请重新共享".into());
        }
        if let Some(sc) = &self.screenshot {
            return autoreleasepool(|_| sc.capture(self.bounds));
        }
        let windows = window::create_window_list(window::kCGWindowListOptionOnScreenOnly, 0)
            .ok_or("无法读取主屏窗口列表")?;
        let mut visible = windows.get_all_values();
        visible.retain(|id| !self.excluded.contains(&(*id as usize as u32)));
        let image = window::create_image_from_array(
            CGDisplay::main().bounds(),
            core_foundation::array::CFArray::from_copyable(&visible),
            window::kCGWindowImageDefault,
        ).ok_or("无法获取主屏画面，请检查屏幕录制权限")?;
        Ok(rgb(&image, self.bounds))
    }
}

fn excluded_indices(ids: impl Iterator<Item = u32>, excluded: [u32; 2]) -> Option<[usize; 2]> {
    let mut found = [None; 2];
    for (index, number) in ids.enumerate() {
        if let Some(slot) = excluded.iter().position(|&id| id == number) {
            found[slot] = Some(index);
        }
    }
    Some([found[0]?, found[1]?])
}

impl Screenshot {
    fn new(manager: &'static AnyClass, display_id: u32, bounds: Bounds, excluded: [u32; 2]) -> Result<Self, String> {
        let content = AnyClass::get(c"SCShareableContent").ok_or("无法读取屏幕列表")?;
        let filter = AnyClass::get(c"SCContentFilter").ok_or("无法创建共享范围")?;
        let config = AnyClass::get(c"SCStreamConfiguration").ok_or("无法创建共享配置")?;
        let (send, receive) = mpsc::channel();
        // The block is copied by ScreenCaptureKit. No borrowed pointers escape it.
        let block = RcBlock::new(move |list: *mut AnyObject, _: *mut AnyObject| unsafe {
            if list.is_null() {
                let _ = send.send(Err("无法读取屏幕列表，请检查屏幕录制权限并重启 AIPP"));
                return;
            }
            let displays: Retained<AnyObject> = msg_send![list, displays];
            let count: usize = msg_send![&*displays, count];
            for i in 0..count {
                let display: Retained<AnyObject> = msg_send![&*displays, objectAtIndex: i];
                let id: u32 = msg_send![&*display, displayID];
                if id != display_id {
                    continue;
                }
                let windows: Retained<AnyObject> = msg_send![list, windows];
                let count: usize = msg_send![&*windows, count];
                let ids = (0..count).map(|index| {
                    let window: Retained<AnyObject> = msg_send![&*windows, objectAtIndex: index];
                    msg_send![&*window, windowID]
                });
                let Some(indices) = excluded_indices(ids, excluded) else {
                    let _ = send.send(Err("未能从共享画面排除悬浮条与标注层，请重新连接"));
                    return;
                };
                let hidden: Retained<AnyObject> = msg_send![objc2::class!(NSMutableArray), array];
                for index in indices {
                    let window: Retained<AnyObject> = msg_send![&*windows, objectAtIndex: index];
                    let _: () = msg_send![&*hidden, addObject: &*window];
                }
                let alloc: objc2::rc::Allocated<AnyObject> = msg_send![filter, alloc];
                let value: Option<Retained<AnyObject>> =
                    msg_send![alloc, initWithDisplay: &*display, excludingWindows: &*hidden];
                let _ = send.send(value.map(Filter).ok_or("创建主屏共享窗口过滤器失败"));
                return;
            }
            let _ = send.send(Err("主显示器已断开，请重新共享"));
        });
        unsafe {
            let _: () = msg_send![content, getShareableContentExcludingDesktopWindows: Bool::NO,
                onScreenWindowsOnly: Bool::NO, completionHandler: &*block];
            let filter = receive
                .recv_timeout(Duration::from_secs(8))
                .map_err(|error| format!("读取共享窗口列表失败：{error}"))??;
            let config: Retained<AnyObject> = msg_send![config, new];
            let _: () = msg_send![&*config, setWidth: bounds.width as usize];
            let _: () = msg_send![&*config, setHeight: bounds.height as usize];
            let _: () = msg_send![&*config, setShowsCursor: Bool::NO];
            Ok(Self { manager, filter, config })
        }
    }

    fn capture(&self, bounds: Bounds) -> Result<RgbImage, String> {
        let (send, receive) = mpsc::channel();
        let block = RcBlock::new(move |image: *mut std::ffi::c_void, _: *mut AnyObject| {
            // The CGImageRef belongs to ScreenCaptureKit for this callback only.
            let pixels = if image.is_null() {
                None
            } else {
                let image = unsafe { CGImageRef::from_ptr(image.cast()) }.to_owned();
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rgb(&image, bounds))).ok()
            };
            let _ = send.send(pixels);
        });
        unsafe {
            let _: () = msg_send![self.manager, captureImageWithFilter: &*self.filter.0,
                configuration: &*self.config, completionHandler: &*block];
        }
        receive
            .recv_timeout(Duration::from_secs(5))
            .ok()
            .flatten()
            .ok_or_else(|| "屏幕采集失败，请检查屏幕录制权限或重新共享".into())
    }
}

#[cfg(test)]
#[path = "mac_capture_tests.rs"]
mod tests;
