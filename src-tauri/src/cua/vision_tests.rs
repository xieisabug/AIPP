use super::*;
use crate::cua::{capture::Transform, source::Bounds};
use std::time::Instant;

#[test]
fn test_cua_checkbox_mapping_and_receipts_stay_in_screenshot_coordinates() {
    for (bounds, norm, desktop) in [
        (Bounds { x: 1440, y: 0, width: 1920, height: 1080 }, [499, 531], [2398, 573]),
        (Bounds { x: 1440, y: 0, width: 1920, height: 1080 }, [499, 624], [2398, 674]),
        (Bounds { x: -1920, y: -120, width: 1920, height: 1080 }, [499, 531], [-962, 453]),
        (Bounds { x: 0, y: 0, width: 1440, height: 900 }, [499, 621], [719, 559]),
    ] {
        let map = Transform::new(bounds).unwrap();
        let command = format!("click {} {}", norm[0], norm[1]);
        let Some(DslCommand::Act { point: Some(point), .. }) = parse_dsl_line(&command) else {
            panic!("invalid click");
        };
        assert_eq!(map.norm_point(point), Some(desktop));
        let raw = format!("点击 ({},{})", desktop[0], desktop[1]);
        let receipt = tools::action_feedback(Kind::Click, "", &raw, map, desktop);
        assert_eq!(receipt, format!("点击（截图归一化坐标 {} {}）", norm[0], norm[1]));
        let named = tools::action_feedback(Kind::Click, "投影仪", "点击「投影仪」", map, desktop);
        assert_eq!(named, format!("点击「投影仪」（截图归一化坐标 {} {}）", norm[0], norm[1]));
    }
}

#[test]
fn test_cua_external_checkbox_preview_round_trip_and_local_change() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let map = Transform::new(Bounds { x: 1440, y: 0, width: 1920, height: 1080 }).unwrap();
    let submitted = Instant::now();
    let fresh = submitted + Duration::from_millis(100);
    let mut pixels = image::RgbImage::from_pixel(1920, 1080, image::Rgb([255; 3]));
    let before = Frame::from_pixels(pixels.clone(), map, submitted);
    let point = [2398, 573];
    assert_eq!(execution::click_change(&before, &before, point, submitted), None);
    pixels.put_pixel(20, 10, image::Rgb([0; 3]));
    let clock = Frame::from_pixels(pixels.clone(), map, fresh);
    assert_eq!(execution::click_change(&before, &clock, point, submitted), Some(false));
    for horizontal in 950..968 {
        for vertical in 564..582 {
            pixels.put_pixel(horizontal, vertical, image::Rgb([12, 117, 101]));
        }
    }
    let checked = Frame::from_pixels(pixels, map, fresh);
    assert_eq!(execution::click_change(&before, &checked, point, submitted), Some(true));
    let jpeg = STANDARD.decode(checked.planning_jpeg().unwrap()).unwrap();
    let preview = image::load_from_memory(&jpeg).unwrap().into_rgb8();
    assert_eq!(preview.dimensions(), (1600, 900));
    let mut sums = [0u64; 3];
    for (horizontal, vertical, pixel) in preview.enumerate_pixels() {
        if pixel[0] < 80 {
            sums[0] += u64::from(horizontal);
            sums[1] += u64::from(vertical);
            sums[2] += 1;
        }
    }
    assert!(sums[2] > 150);
    let normalized = |sum: u64, length: u32| (sum as f64 * 1000. / sums[2] as f64 / f64::from(length)).round();
    let hit = map.norm_point([normalized(sums[0], preview.width()), normalized(sums[1], preview.height())]).unwrap();
    assert!(hit[0].abs_diff(point[0]) <= 1 && hit[1].abs_diff(point[1]) <= 1, "{hit:?}");
}

#[test]
fn test_cua_unverified_click_pauses_follow_up_clicks_but_preserves_typing() {
    for kind in [Kind::Click, Kind::DoubleClick] {
        assert!(needs_click_review(true, kind));
        assert!(!needs_click_review(false, kind));
    }
    for kind in [Kind::Key, Kind::Type] {
        assert!(!needs_click_review(true, kind));
    }
}

#[test]
fn test_cua_screen_references_are_labeled_and_current_frame_is_last() {
    let references = [(1, Arc::from("first")), (3, Arc::from("third"))];
    let messages = build_rolling_messages(&VecDeque::new(), "当前 N=2", "current", None, &references);
    let parts = messages[0].content.parts();
    assert_eq!(parts.len(), 6);
    for (index, (number, jpeg)) in references.iter().enumerate() {
        let label = parts[index * 2].as_text().unwrap();
        assert!(label.contains(&format!("N={number}")) && label.contains("不可据此操作"));
        let url = parts[index * 2 + 1].as_binary().unwrap().clone().into_url();
        assert!(url.ends_with(jpeg.as_ref()));
    }
    assert_eq!(parts[4].as_text(), Some("当前 N=2"));
    assert!(parts[5].as_binary().unwrap().clone().into_url().ends_with("current"));
}
