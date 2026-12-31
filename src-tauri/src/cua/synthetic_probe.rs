//! Opt-in latency comparison. No capture, window input or desktop command execution.
use super::*;
use crate::cua::{capture::Transform, source::Bounds};
use std::time::Instant;

pub(super) fn fixture(x: u32, y: u32) -> Frame {
    let pixels = image::RgbImage::from_fn(2560, 1440, |i, j| {
        let rgb = if i.abs_diff(x) < 76 && j.abs_diff(y) < 36 {
            [0, 156, 80]
        } else if i < 360 {
            [38, 46, 64]
        } else if j < 90 || i % 260 < 6 || j % 125 < 5 {
            [224, 231, 243]
        } else if i % 260 > 40 && i % 260 < 185 && j % 125 > 40 && j % 125 < 50 {
            [105, 115, 128]
        } else {
            [250, 250, 252]
        };
        image::Rgb(rgb)
    });
    let map = Transform::new(Bounds { x: 0, y: 0, width: 2560, height: 1440 }).unwrap();
    Frame::from_pixels(pixels, map, Instant::now())
}

#[cfg(debug_assertions)]
pub(crate) async fn run(handle: &AppHandle) -> bool {
    let Ok(models) = std::env::var("AIPP_CUA_BENCH_MODELS") else {
        eprintln!("Set AIPP_CUA_BENCH_MODELS to the approved vision models first.");
        return false;
    };
    let Ok(db) = LLMDatabase::new(handle) else { return false };
    let mut clients = Vec::new();
    for key in models.split(';').take(6) {
        let Ok(model) = resolve(&db, key) else {
            println!("CUA_BENCH unavailable {key}");
            continue;
        };
        let Ok(client) = build_client(handle, &model, None).await else {
            println!("CUA_BENCH init_failed {key}");
            continue;
        };
        clients.push((key, client));
    }
    if clients.is_empty() { return false; }
    let mut hits = 0;
    for (round, (x, y)) in [(1920, 1080), (1920, 1080), (760, 460)].into_iter().enumerate() {
        let frame = fixture(x, y);
        let start = Instant::now();
        let jpeg = if round == 0 { frame.jpeg().unwrap().to_owned() } else { frame.planning_jpeg().unwrap() };
        println!("CUA_BENCH fixture={round} bytes={} encode_ms={}", jpeg.len(), start.elapsed().as_millis());
        for (key, client) in &clients {
            let messages = build_rolling_messages(&VecDeque::new(),
                "只有当前屏幕。用户目标：单击唯一绿色按钮中心。仅输出一条 click X Y。", &jpeg, None, &[]);
            let request = ChatRequest::new(messages).with_system(operate_prompt());
            let mut options = ChatOptions::default().with_temperature(0.1).with_include_usage(true);
            if let Some(e) = minimal_thinking_effort(client.adapter(), client.model()) {
                options = options.with_reasoning_effort(e);
            }
            let response = tokio::time::timeout(VISION_TIMEOUT,
                client.stream_with_checked_callback(request, Some(&options), |_| Ok(()),
                    |error| diag::ModelFailure::from_api(&error).message("视觉测速"))).await;
            let reply = match response {
                Ok(Ok(reply)) => reply,
                Ok(Err(reason)) => { println!("CUA_BENCH {key} round={round} {reason}"); continue; }
                Err(_) => { println!("CUA_BENCH {key} round={round} timeout"); continue; }
            };
            let point = match parse_dsl_line(strip_think(&reply.text).trim()) {
                Some(DslCommand::Act { kind: Kind::Click, point: Some(p), .. }) => frame.transform.norm_point(p),
                _ => None,
            };
            let hit = point.is_some_and(|[i,j]| i.abs_diff(x as i32) < 76 && j.abs_diff(y as i32) < 36);
            if hit { hits += 1; }
            println!("CUA_BENCH {key} round={round} hit={hit} point={point:?} first_ms={:?} total_ms={}",
                reply.content_ttft_ms, reply.total_ms);
        }
    }
    println!("CUA_BENCH hits={hits} requests={}", clients.len() * 3);
    hits > 0
}
