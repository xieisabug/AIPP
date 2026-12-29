use super::*;
use super::synthetic_probe::fixture;

#[test]
fn test_cua_compact_encoding_preserves_physical_coordinates_and_native_detail() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let frame = fixture(1920, 1080);
    let now = std::time::Instant::now();
    let small = frame.planning_jpeg().unwrap();
    let compact_ms = now.elapsed().as_millis();
    let now = std::time::Instant::now();
    let large = frame.jpeg().unwrap();
    println!("CUA_ENCODE compact_ms={compact_ms} full_ms={} compact_bytes={} full_bytes={}",
        now.elapsed().as_millis(), small.len(), large.len());
    let decode = |encoded: &str| image::load_from_memory(&STANDARD.decode(encoded).unwrap()).unwrap().into_rgb8();
    let preview = decode(&small);
    assert_eq!(preview.dimensions(), (1600, 900));
    assert!(preview.get_pixel(1200, 675)[1] > 130);
    assert_eq!(decode(large).dimensions(), (2560, 1440));
    assert_eq!(frame.transform.norm_point([750., 750.]), Some([1920, 1080]));
    assert!(small.len() < large.len());
    assert!(matches!(parse_dsl_line("detail"), Some(DslCommand::Detail)));
    assert!(parse_dsl_line("detail click").is_none());
}

#[test]
fn test_cua_preview_handles_thin_portrait_and_small_images() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use crate::cua::{capture::Transform, source::Bounds};
    for (width, height, expected) in [(1, 1800, (1, 1600)), (901, 1801, (800, 1600)), (70, 42, (70, 42))] {
        let map = Transform::new(Bounds { x: -500, y: -20, width, height }).unwrap();
        let pixels = image::RgbImage::from_pixel(width as u32, height as u32, image::Rgb([10, 200, 70]));
        let frame = Frame::from_pixels(pixels, map, std::time::Instant::now());
        let bytes = STANDARD.decode(frame.planning_jpeg().unwrap()).unwrap();
        let preview = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(preview.dimensions(), expected);
        assert!(preview.get_pixel(expected.0 - 1, expected.1 - 1)[1] > 190);
    }
}

#[test]
fn test_cua_compact_controls_prioritize_names_over_long_web_content() {
    use crate::cua::ui_tree::{UiNode, control_list};
    let mut nodes: Vec<_> = (0..300).map(|i| UiNode {
        name: format!("正文内容第{i}项"), role: "文本", control_type: 50020,
        rect: [0; 4], center: [0; 2], norm: [100, 420],
    }).collect();
    nodes.last_mut().unwrap().name = "确定".into();
    let compact = control_list(&nodes, Some("点击确定"));
    assert!(compact.starts_with("文本「确定」[100,420]"));
    assert!(compact.chars().count() < 2300);
    assert!(control_list(&nodes, None).contains("正文内容第298项"));
}

#[test]
fn test_cua_drawing_preview_is_separate_from_native_capture() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use crate::cua::{capture::Transform, source::Bounds};
    let bounds = Bounds { x: -20, y: 0, width: 120, height: 80 };
    let frame = Frame::from_pixels(image::RgbImage::new(120, 80), Transform::new(bounds).unwrap(), std::time::Instant::now());
    let mut png = std::io::Cursor::new(Vec::new());
    let layer = image::RgbaImage::from_pixel(120, 80, image::Rgba([0,255,0,255]));
    layer.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let overlay = frame.composite(&STANDARD.encode(png.into_inner())).unwrap();
    assert!(!frame.same_image(&overlay));
    assert_eq!(frame.transform, overlay.transform);
    assert!(frame.composite("not a png").is_none());
}

#[test]
fn test_cua_inline_drawing_stream_and_feedback_boundary() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut lines = Lines::default();
    lines.feed("annotate\nbox 50 10 ", &tx);
    lines.feed("80 90 @goal\ndone \"已标注\"\n[执行反馈] 成功\nclick 12 34\n", &tx);
    let map = crate::cua::capture::Transform::new(crate::cua::source::Bounds { x:0,y:0,width:800,height:600 }).unwrap();
    assert_eq!(rx.try_recv().unwrap(), "annotate");
    assert!(matches!(draw::parse(&rx.try_recv().unwrap(), map), Some(draw::Command::Draw(_))));
    assert!(matches!(draw::parse(&rx.try_recv().unwrap(), map), Some(draw::Command::Done(_))));
    assert!(rx.try_recv().is_err());
    assert!(draw::parse("click 12 34", map).is_none());
}
