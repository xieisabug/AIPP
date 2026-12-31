use super::*;

fn application(pid: i32) -> Result<Focus, FocusIssue> {
    Ok(Focus { app: CFString::new("fixture").as_CFType(), pid, field: None })
}

#[tokio::test]
async fn test_macos_switch_drops_cross_app_pixels_and_nodes_and_resamples() {
    for switch_after_read in [false, true] {
        let mut inspections = 0;
        let mut captures = 0;
        let frame = stable_frame(
            || {
                inspections += 1;
                application(if inspections <= 1 + usize::from(switch_after_read) { 1 } else { 2 })
            },
            |current| Tree { nodes: current.into_iter().map(|app| {
                Node::new(String::new(), app.pid.to_string(), [0, 0, 1, 1], false).unwrap()
            }).collect(), ..Tree::default() },
            || {
                captures += 1;
                Ok(image::RgbImage::new(captures, 1))
            },
        ).await.unwrap().unwrap();
        assert_eq!(captures, 1 + u32::from(switch_after_read));
        assert_eq!(frame.pixels.width(), captures);
        assert!(frame.tree.nodes.is_empty());
    }
}

#[tokio::test]
async fn test_macos_missing_ax_application_still_captures_without_nodes() {
    let frame = stable_frame(
        || Err(FocusIssue::Application),
        |current| { assert!(current.is_none()); Tree::default() },
        || Ok(image::RgbImage::new(2, 1)),
    ).await.unwrap().unwrap();
    assert!(frame.tree.nodes.is_empty());
    assert_eq!(frame.pixels.width(), 2);
}

#[tokio::test]
async fn test_macos_changing_focus_retries_only_briefly() {
    let mut inspections = 0;
    let frame = stable_frame(
        || {
            inspections += 1;
            Err(FocusIssue::Changed)
        },
        |_| panic!(),
        || panic!(),
    ).await.unwrap();
    assert_eq!(inspections, 3);
    assert_eq!(frame.err(), Some(FocusIssue::Changed.reason()));
}

#[tokio::test]
async fn test_macos_protection_never_retries_or_publishes_even_after_capture() {
    for issue in [FocusIssue::Session, FocusIssue::Locked, FocusIssue::Secure,
        FocusIssue::Recording, FocusIssue::Accessibility] {
        for failure_at in 1..=3 {
            let mut inspections = 0;
            let mut captured = false;
            let frame = stable_frame(
                || {
                    inspections += 1;
                    if inspections == failure_at { Err(issue) } else { application(1) }
                },
                |_| Tree::default(),
                || {
                    captured = true;
                    Ok(image::RgbImage::new(1, 1))
                },
            ).await.unwrap();
            assert_eq!(frame.err(), Some(issue.reason()));
            assert_eq!(inspections, failure_at);
            assert_eq!(captured, failure_at == 3);
        }
    }
}
