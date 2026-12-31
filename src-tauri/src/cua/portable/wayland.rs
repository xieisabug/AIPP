//! Native ScreenCast portal. No RemoteDesktop session or injected input.
//! GStreamer is loaded only on Wayland so missing plugins cannot prevent
//! the user from launching AIPP on X11 or using unrelated features.
use super::{Bounds, Sample, Transform};
use ashpd::desktop::{
    screencast::{CursorMode, Screencast, SourceType},
    PersistMode, Session,
};
use libloading::Library;
use std::{
    ffi::{c_char, c_void, CString},
    os::fd::{AsRawFd, OwnedFd},
    ptr,
    sync::OnceLock,
};

type Object = *mut c_void;
const MISSING: &str = "需要 GStreamer 1.0、appsink、videoconvert 和 PipeWire 采集插件";

// Resolve the stable C ABI once. Keep both libraries loaded for the process
// lifetime: GStreamer installs global types, callbacks and plugin registries.
macro_rules! gst_api {
    ($($lib:ident $name:ident($($arg:ty),*) -> $result:ty;)+) => {
        struct Api {
            _core: Library,
            _app: Library,
            $($name: unsafe extern "C" fn($($arg),*) -> $result,)+
        }
        impl Api {
            fn load() -> Result<Self,libloading::Error> {
                unsafe {
                    let core = Library::new("libgstreamer-1.0.so.0")?;
                    let app = Library::new("libgstapp-1.0.so.0")?;
                    Ok(Self {
                        $($name: *gst_api!(@lib $lib core app).get(concat!(stringify!($name),"\0").as_bytes())?,)+
                        _core: core, _app: app,
                    })
                }
            }
        }
    };
    (@lib core $c:ident $a:ident) => { $c };
    (@lib app $c:ident $a:ident) => { $a };
}

gst_api! {
    core gst_init_check(*mut i32,*mut *mut *mut c_char,*mut Object) -> i32;
    core gst_element_factory_find(*const c_char) -> Object;
    core gst_parse_launch(*const c_char,*mut Object) -> Object;
    core gst_bin_get_by_name(Object,*const c_char) -> Object;
    core gst_element_set_state(Object,i32) -> i32;
    core gst_object_unref(Object) -> ();
    core gst_mini_object_unref(Object) -> ();
    app gst_app_sink_try_pull_sample(Object,u64) -> Object;
    app gst_app_sink_is_eos(Object) -> i32;
    core gst_sample_get_caps(Object) -> Object;
    core gst_caps_get_structure(Object,u32) -> Object;
    core gst_structure_get_int(Object,*const c_char,*mut i32) -> i32;
    core gst_sample_get_buffer(Object) -> Object;
    core gst_buffer_get_size(Object) -> usize;
    core gst_buffer_extract(Object,usize,Object,usize) -> usize;
}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let gst = Api::load().ok()?;
        let ok = unsafe { (gst.gst_init_check)(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        (ok != 0).then_some(gst)
    })
    .as_ref()
    .ok_or_else(|| MISSING.into())
}

pub fn check_plugins() -> Result<(), String> {
    let gst = api()?;
    for name in [c"pipewiresrc", c"videoconvert", c"appsink", c"capsfilter"] {
        let plugin = unsafe { (gst.gst_element_factory_find)(name.as_ptr()) };
        if plugin.is_null() {
            return Err(MISSING.into());
        }
        unsafe { (gst.gst_object_unref)(plugin) };
    }
    Ok(())
}

struct Grant(Option<Session<'static, Screencast<'static>>>);

impl Drop for Grant {
    fn drop(&mut self) {
        // Also close on cancellation while the system picker is still open.
        if let Some(session) = self.0.take() {
            tokio::spawn(async move {
                let _ = session.close().await;
            });
        }
    }
}

pub struct Stream {
    gst: &'static Api,
    pipeline: Object,
    sink: Object,
    _remote: OwnedFd,
    _grant: Grant,
}

impl Stream {
    pub async fn open() -> Result<Self, String> {
        let gst = api()?;
        let portal = Screencast::new().await.map_err(|_| "无法连接 XDG 屏幕共享服务")?;
        let grant = Grant(Some(portal.create_session().await.map_err(|_| "无法创建屏幕共享会话")?));
        let session = grant.0.as_ref().unwrap();
        portal
            .select_sources(
                session,
                CursorMode::Hidden,
                SourceType::Monitor.into(),
                false,
                None,
                PersistMode::DoNot,
            )
            .await
            .and_then(|r| r.response())
            .map_err(|_| "系统不支持单屏共享")?;
        let response = portal
            .start(session, None)
            .await
            .and_then(|r| r.response())
            .map_err(|_| "已取消共享或系统未授权")?;
        let [stream] = response.streams() else { return Err("请只选择一个显示器".into()) };
        if stream.source_type().is_some_and(|kind| kind != SourceType::Monitor) {
            return Err("共享来源不是显示器".into());
        }
        let remote =
            portal.open_pipe_wire_remote(session).await.map_err(|_| "无法连接 PipeWire")?;
        let description = CString::new(format!(
            "pipewiresrc fd={} path={} ! videoconvert ! video/x-raw,format=RGBA ! appsink name=frames max-buffers=1 drop=true sync=false",
            remote.as_raw_fd(), stream.pipe_wire_node_id())).unwrap();
        // Only integer descriptors supplied by the portal enter the pipeline.
        unsafe {
            let pipeline = (gst.gst_parse_launch)(description.as_ptr(), ptr::null_mut());
            if pipeline.is_null() {
                return Err(MISSING.into());
            }
            let sink = (gst.gst_bin_get_by_name)(pipeline, c"frames".as_ptr());
            let result = Self { gst, pipeline, sink, _remote: remote, _grant: grant };
            if sink.is_null() || (gst.gst_element_set_state)(pipeline, 4) == 0 {
                return Err("无法启动 PipeWire 视频流".into());
            }
            Ok(result)
        }
    }

    pub async fn frame(&self) -> Result<Sample, String> {
        // Short waits let cancellation drop the pipeline even on a stalled stream.
        loop {
            let sample = unsafe { (self.gst.gst_app_sink_try_pull_sample)(self.sink, 80_000_000) };
            if !sample.is_null() {
                let result = self.decode(sample);
                unsafe { (self.gst.gst_mini_object_unref)(sample) };
                return result;
            }
            if unsafe { (self.gst.gst_app_sink_is_eos)(self.sink) } != 0 {
                return Err("系统已结束屏幕共享，请重新连接".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    fn decode(&self, sample: Object) -> Result<Sample, String> {
        let gst = self.gst;
        let mut bounds = Bounds { x: 0, y: 0, width: 0, height: 0 };
        // Structures and buffer are borrowed until the sample is released.
        unsafe {
            let caps = (gst.gst_sample_get_caps)(sample);
            if caps.is_null() {
                return Err("视频流缺少格式".into());
            }
            let info = (gst.gst_caps_get_structure)(caps, 0);
            if info.is_null()
                || (gst.gst_structure_get_int)(info, c"width".as_ptr(), &mut bounds.width) == 0
                || (gst.gst_structure_get_int)(info, c"height".as_ptr(), &mut bounds.height) == 0
            {
                return Err("无法读取共享画面尺寸".into());
            }
            Transform::new(bounds)?;
            let buffer = (gst.gst_sample_get_buffer)(sample);
            let length = bounds.width as usize * bounds.height as usize * 4;
            if buffer.is_null() || (gst.gst_buffer_get_size)(buffer) != length {
                return Err("不支持此共享画面布局".into());
            }
            let mut bytes = vec![0u8; length];
            if (gst.gst_buffer_extract)(buffer, 0, bytes.as_mut_ptr().cast(), length) != length {
                return Err("共享画面不完整".into());
            }
            let mut pixels = image::RgbImage::new(bounds.width as u32, bounds.height as u32);
            for (pixel, rgba) in pixels.pixels_mut().zip(bytes.chunks_exact(4)) {
                pixel.0.copy_from_slice(&rgba[..3]);
            }
            Ok(Sample { pixels, tree: Default::default() })
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            (self.gst.gst_element_set_state)(self.pipeline, 1); // GST_STATE_NULL
            if !self.sink.is_null() {
                (self.gst.gst_object_unref)(self.sink);
            }
            (self.gst.gst_object_unref)(self.pipeline);
        }
    }
}
