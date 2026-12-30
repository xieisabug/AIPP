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
}

impl Display {
    pub fn open(bounds: Bounds) -> Result<Self, String> {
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
            .map(|manager| autoreleasepool(|_| Screenshot::new(manager, id, bounds)))
            .transpose()?;
        Ok(Self { id, bounds, screenshot })
    }

    pub fn capture(&self) -> Result<RgbImage, String> {
        if CGDisplay::main().id != self.id || geometry() != self.bounds {
            return Err("主显示器已改变，请重新共享".into());
        }
        if let Some(sc) = &self.screenshot {
            return autoreleasepool(|_| sc.capture(self.bounds));
        }
        let image = CGDisplay::main().image().ok_or("无法获取主屏画面，请检查屏幕录制权限")?;
        Ok(rgb(&image, self.bounds))
    }
}

impl Screenshot {
    fn new(manager: &'static AnyClass, display_id: u32, bounds: Bounds) -> Result<Self, String> {
        let content = AnyClass::get(c"SCShareableContent").ok_or("无法读取屏幕列表")?;
        let filter = AnyClass::get(c"SCContentFilter").ok_or("无法创建共享范围")?;
        let config = AnyClass::get(c"SCStreamConfiguration").ok_or("无法创建共享配置")?;
        let (send, receive) = mpsc::channel();
        // The block is copied by ScreenCaptureKit. No borrowed pointers escape it.
        let block = RcBlock::new(move |list: *mut AnyObject, _: *mut AnyObject| unsafe {
            if list.is_null() {
                let _ = send.send(None);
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
                let empty: Retained<AnyObject> = msg_send![objc2::class!(NSArray), array];
                let alloc: objc2::rc::Allocated<AnyObject> = msg_send![filter, alloc];
                let value: Option<Retained<AnyObject>> =
                    msg_send![alloc, initWithDisplay: &*display, excludingWindows: &*empty];
                let _ = send.send(value.map(Filter));
                return;
            }
            let _ = send.send(None);
        });
        unsafe {
            let _: () = msg_send![content, getShareableContentWithCompletionHandler: &*block];
            let filter = receive
                .recv_timeout(Duration::from_secs(8))
                .ok()
                .flatten()
                .ok_or("无法读取主显示器，请检查屏幕录制权限并重启 AIPP")?;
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
