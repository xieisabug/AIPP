//! X11 captures the primary monitor and acts only on validated AT-SPI
//! objects. Wayland obtains a single, view-only stream via the system portal.
use super::{wayland, Bounds, Dispatch, Kind, Node, Reply, Sample, Transform};
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::{randr::ConnectionExt, xproto::Window},
    rust_connection::RustConnection,
};

#[path = "atspi.rs"]
mod atspi;
#[path = "wayland.rs"]
mod portal;

pub fn probe() -> Result<Bounds, String> {
    if wayland() {
        portal::check_plugins()?;
        // The actual dimensions arrive with the portal's first video frame.
        Ok(Bounds { x: 0, y: 0, width: 1280, height: 720 })
    } else {
        Ok(Display::connect()?.bounds)
    }
}

pub enum Backend {
    X11(Display, atspi::Desktop),
    Portal(portal::Stream),
}

impl Backend {
    pub async fn open(bounds: Bounds) -> Result<Self, String> {
        if wayland() {
            return Ok(Self::Portal(portal::Stream::open().await?));
        }
        let display = Display::connect()?;
        if display.bounds != bounds {
            return Err("主显示器已变化，请重新共享".into());
        }
        Ok(Self::X11(display, atspi::Desktop::connect().await?))
    }

    pub async fn frame(&mut self) -> Result<Option<Sample>, String> {
        let (display, desktop) = match self {
            Self::Portal(stream) => return stream.frame().await.map(Some),
            Self::X11(display, desktop) => (display, desktop),
        };
        let desktop = &*desktop;
        let frame = super::guarded_capture(|| desktop.controls(), || display.capture()).await?;
        Ok(frame.map(|(pixels, nodes)| Sample { pixels, tree: super::Tree { nodes } }))
    }

    pub async fn act(&self, cmd: &Dispatch) -> Reply {
        match self {
            Self::Portal(_) => Reply::Rejected("当前 Portal 会话仅共享屏幕，无法输入"),
            Self::X11(display, desktop) => {
                if !display.unchanged() {
                    return Reply::Rejected("主显示器已变化");
                }
                desktop.act(cmd).await
            }
        }
    }
}

pub struct Display {
    connection: RustConnection,
    root: Window,
    monitor: u32,
    bounds: Bounds,
    layout: PixelLayout,
}

fn primary(conn: &RustConnection, root: Window) -> Result<(u32, Bounds), String> {
    let monitors = conn
        .randr_get_monitors(root, true)
        .map_err(|_| "无法查询 XRandR 显示器")?
        .reply()
        .map_err(|_| "需要支持显示器查询的 XRandR 1.5")?
        .monitors;
    let m = monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| monitors.first())
        .ok_or("未找到 X11 显示器")?;
    let bounds =
        Bounds { x: m.x.into(), y: m.y.into(), width: m.width.into(), height: m.height.into() };
    Transform::new(bounds)?;
    Ok((m.name, bounds))
}

impl Display {
    fn connect() -> Result<Self, String> {
        let (connection, index) = x11rb::connect(None).map_err(|_| "无法连接 X11 桌面")?;
        let screen = &connection.setup().roots[index];
        let root = screen.root;
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == screen.root_visual)
            .ok_or("无法读取 X11 像素布局")?;
        let layout = PixelLayout::from_visual_type(*visual).map_err(|_| "不支持此 X11 色彩格式")?;
        let (monitor, bounds) = primary(&connection, root)?;
        Ok(Self { connection, root, monitor, bounds, layout })
    }

    fn unchanged(&self) -> bool {
        primary(&self.connection, self.root)
            .is_ok_and(|current| current == (self.monitor, self.bounds))
    }

    fn capture(&self) -> Result<image::RgbImage, String> {
        if !self.unchanged() {
            return Err("主显示器已变化，请重新共享".into());
        }
        let b = self.bounds;
        let (image, _) = Image::get(
            &self.connection,
            self.root,
            b.x as i16,
            b.y as i16,
            b.width as u16,
            b.height as u16,
        )
        .map_err(|_| "获取 X11 画面失败")?;
        Ok(image::RgbImage::from_fn(b.width as u32, b.height as u32, |x, y| {
            let (r, g, b) = self.layout.decode(image.get_pixel(x as u16, y as u16));
            image::Rgb([(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8])
        }))
    }
}
