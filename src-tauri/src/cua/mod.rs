//! Desktop sharing is started only from a local Butler private conversation.
mod action;
#[cfg(any(windows, target_os = "macos"))]
mod shortcuts;
#[cfg(any(windows, target_os = "macos"))]
mod controls;
#[cfg(any(windows, target_os = "macos"))]
mod protection;
mod frame;
mod bounds;
#[cfg(windows)]
mod capture;
#[cfg(any(not(windows), test))]
pub(crate) mod portable;
#[cfg(not(windows))]
pub(crate) use portable::{capture, input, native, source, ui_tree};
pub(crate) mod commands;
mod task;
mod screens;

// Text enters from the toolbar, speech recognition and model-generated desktop actions.
pub(crate) const TEXT_BYTES: usize = 2 * 1024 * 1024;
mod execution;
mod dispatch;
mod drawing;
pub(crate) mod speech;
mod observe;
pub(crate) mod diagnostics;
pub(crate) mod replay;
mod geometry;
#[cfg(windows)]
mod input;
pub mod live;
#[cfg(windows)]
mod native;
pub mod session;
#[cfg(windows)]
pub mod source;
mod tools;
#[cfg(windows)]
mod ui_tree;
pub mod vision;
pub mod voice;
pub mod windows;

use serde::Deserialize;
use serde_json::{json, Value};
use session::{Mark, Phase, Session, Version};
use std::collections::HashSet;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex;

pub const HOST: &str = "butler_experiment";
pub const BAR: &str = "cua_bar";
pub const OVERLAY: &str = "cua_overlay";
pub const TEST: &str = "cua_test";
pub const SOURCE: &str = "local-test";

pub fn overlay_label(index: usize) -> String {
    if index == 0 {
        OVERLAY.to_owned()
    } else {
        format!("{OVERLAY}_{index}")
    }
}

pub fn is_overlay_label(label: &str) -> bool {
    label == OVERLAY || label.starts_with("cua_overlay_")
}

pub fn is_cua_window(label: &str) -> bool {
    label == BAR || label == TEST || is_overlay_label(label)
}

#[derive(Default)]
pub struct Runtime(pub Mutex<Desktop>);

#[derive(Default)]
pub struct Desktop {
    pub candidates: Vec<source::Source>,
    pub live: Option<live::Live>,
    pub bar_ready: bool,
    pub session: Session,
    pub layout: Option<Layout>,
    pub window_generation: u64,
    pub visible: bool,
    pub bar_width: Option<f64>,
    pub overlay_ready: bool,
    pub ready_overlays: HashSet<String>,
    pub overlay_regions: Vec<(String, source::Bounds, f64)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Expected {
    session_id: String,
    scope_epoch: u64,
    turn_rev: u64,
}

impl Expected {
    pub fn version(&self) -> Result<Version, String> {
        Ok(Version {
            session_id: self.session_id.parse().map_err(|_| "实时协助会话编号无效")?,
            scope_epoch: self.scope_epoch,
            turn_rev: self.turn_rev,
        })
    }
}

// Positions are relative to the fixture client area, in CSS pixels. Never input targets.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub schedule: [f64; 4],
    pub recipient: [f64; 4],
    pub attachment: [f64; 4],
    pub search: [f64; 4],
    pub help: [f64; 4],
}

impl Desktop {
    pub fn state(&self) -> Value {
        let s = &self.session;
        let phase = match s.phase {
            Phase::Idle => "idle",
            Phase::Connecting => "connecting",
            Phase::Active => "active",
            Phase::Disconnected => "disconnected",
            Phase::Ending => "ending",
        };
        #[cfg(windows)]
        let view_only = false;
        #[cfg(not(windows))]
        let view_only = portable::wayland();
        let notice = self.live.as_ref().map(|l| {
            if let Some(paused) = &l.paused_notice {
                paused.as_str()
            } else if l.notice.is_empty() && !l.task.running && l.queries.is_empty() && l.observe.queries == 0 {
                l.voice_error.as_deref().unwrap_or_default()
            } else {
                l.notice.as_str()
            }
        });
        json!({
            "phase": phase, "conversationId": s.owner, "voice": s.voice,
            "sessionId": s.version.session_id.to_string(), "scopeEpoch": s.version.scope_epoch,
            "turnRev": s.version.turn_rev, "seq": s.seq,
            "sourceId": s.owner.map(|_| self.live.as_ref().map_or(SOURCE, |l| l.source.id.as_str())),
            "sourceName": self.live.as_ref().map(|l| &l.source.name),
            "screenCount": self.live.as_ref().map_or(0, |l| l.screens.len()),
            "notice": notice,
            "hasAnnotations": self.live.as_ref().is_some_and(|l| {
                !l.drawing.shapes.is_empty()
                    || l.ink.is_some()
            }),
            "transcribing": s.voice && self.live.as_ref().is_some_and(|l| l.transcribing),
            "queryRunning": self.live.as_ref().is_some_and(|l| l.observe.queries > 0 || !l.queries.is_empty()),
            "capturePauseReason": self.live.as_ref().and_then(|live| live.paused_notice.as_deref()),
            "taskPaused": self.live.as_ref().is_some_and(|l| l.task.paused),
            "taskRunning": self.live.as_ref().is_some_and(|l| l.task.running || l.task.queued.is_some()),
            "viewOnly": view_only,
            "foregroundAllowed": self.live.as_ref().is_some_and(|l| l.task.foreground.load(std::sync::atomic::Ordering::SeqCst)),
            "foregroundNeeded": self.live.as_ref().is_some_and(|l| l.task.needs_foreground),
            "stepCount": self.live.as_ref().map_or(0, |l| l.sequence.steps),
            "visionCalls": self.live.as_ref().map_or(0, |l| l.vision_calls),
            "progress": self.live.as_ref().map(|l| {
                if l.paused_notice.is_some() || l.task.needs_foreground || !l.task.running && !l.notice.is_empty() {
                    notice.unwrap_or_default()
                } else { &l.task.progress }
            }),
            "providerId": self.live.as_ref().and_then(|l| l.model.as_ref().map(|m| m.llm_provider_id)),
            "voiceAvailable": self.live.as_ref().is_none_or(|l| l.model.is_some() || speech::local_available()),
            "voiceStarting": self.live.as_ref().is_some_and(|l| l.voice_starting),
            "transcript": self.live.as_ref().map(|l| &l.transcript),
            "visionModel": self.live.as_ref().map(|l| &l.vision.name),
            "confirmPrompt": self.live.as_ref().and_then(|l| l.task.confirm.as_ref().map(|c| c.prompt.as_str())),
        })
    }

    pub fn annotation_for(&self, app: &AppHandle, label: &str) -> Value {
        let mut event = self.state();
        event["primary"] = Value::Null;
        event["caption"] = json!("");
        event["shapes"] = json!([]);
        event["actionPulse"] = json!(false);
        event["first"] = json!(label == OVERLAY);
        if let Some(live) = &self.live {
            let region = self.overlay_regions.iter().find(|(l, _, _)| l == label);
            let (area, scale) = if let Some((_, b, s)) = region {
                (Some(*b), *s)
            } else {
                (live.current.as_ref().map(|f| f.transform.bounds), live.scale)
            };
            if let Some(bounds) = area {
                event["origin"] = json!([bounds.x, bounds.y]);
                event["scale"] = json!(scale);
            }
            if let Some(ink) = &live.ink {
                event["actionPulse"] = ink["actionPulse"].clone();
                let in_region = |x: i32, y: i32| area.is_none_or(|b| b.contains(x, y));
                if let Some(primary) = ink.get("primary").filter(|p| p.is_object()) {
                    let px = primary["x"].as_i64().unwrap_or_default() as i32;
                    let py = primary["y"].as_i64().unwrap_or_default() as i32;
                    if in_region(px, py) {
                        event["primary"] = primary.clone();
                        event["caption"] = ink["caption"].clone();
                    }
                }
            }
            if live.paused_notice.is_none() && !live.drawing.shapes.is_empty() {
                let shapes = &live.drawing.shapes;
                let filtered: Vec<Value> = shapes.iter().filter(|shape| {
                    let [x, y, width, height] = std::array::from_fn(|i| shape["rect"][i].as_i64().unwrap_or_default() as i32);
                    area.is_none_or(|region| region.intersects(source::Bounds { x, y, width, height }))
                }).map(|shape| {
                    let mut shown = shape.clone();
                    if let Some(region) = area {
                        let rect = &shape["rect"];
                        let x = rect[0].as_i64().unwrap_or_default() as i32;
                        let y = rect[1].as_i64().unwrap_or_default() as i32;
                        if !region.contains(x, y) { shown["caption"] = json!(""); }
                    }
                    shown
                }).collect();
                event["shapes"] = Value::Array(filtered);
            }
            // Always show the AI's persistent virtual pointer as soon as sharing is active
            // (centered initially, then resting at its last action point between actions).
            if self.session.phase == Phase::Active
                && live.paused_notice.is_none()
                && !live.ink.as_ref().is_some_and(|ink| ink["primary"].is_object())
            {
                if let Some(bounds) = area {
                    let point = live.task.last_point.map(|(_, pt)| pt)
                        .filter(|pt| self.overlay_regions.iter().any(|(_, b, _)| b.contains(pt[0], pt[1])));
                    let resting = point.or_else(|| (label == OVERLAY).then_some([
                        bounds.x + bounds.width / 2, bounds.y + bounds.height / 2,
                    ]));
                    if let Some([x, y]) = resting.filter(|pt| bounds.contains(pt[0], pt[1])) {
                        event["primary"] = json!({"targetId":"assistant","x":x,"y":y});
                    }
                }
            }
            event["message"] = json!(live.message);
            return event;
        }
        let Some(layout) = self.layout.as_ref().filter(|_| self.visible) else { return event };
        let Some(window) = app.get_webview_window(TEST) else { return event };
        let (Ok(origin), Ok(size), Ok(scale)) =
            (window.inner_position(), window.inner_size(), window.scale_factor())
        else {
            return event;
        };
        let (targets, caption): (Vec<_>, _) = match self.session.mark {
            Some(Mark::Three) => (
                vec![
                    ("schedule", "ellipse", layout.schedule),
                    ("recipient", "rect", layout.recipient),
                    ("attachment", "rect", layout.attachment),
                ],
                "这里可以定时发送",
            ),
            Some(Mark::TwoCircles) => (
                vec![
                    ("recipient", "ellipse", layout.recipient),
                    ("attachment", "ellipse", layout.attachment),
                ],
                "",
            ),
            Some(Mark::Search) => (vec![("search", "rect", layout.search)], "接下来打开搜索"),
            Some(Mark::Help) => (vec![("help", "rect", layout.help)], "好，改成帮助"),
            None => return event,
        };
        let viewport =
            geometry::Viewport { origin: [origin.x, origin.y], size: [size.width, size.height], scale };
        event["origin"] = json!(viewport.origin);
        event["scale"] = json!(scale);
        let mut shapes = Vec::new();
        for (index, (id, kind, rect)) in targets.into_iter().enumerate() {
            let Some([left, top, w, h]) = viewport.target(rect) else { continue };
            if index == 0 {
                event["primary"] = json!({"targetId": id, "x": left + w * 0.54, "y": top + h * 0.72});
                event["caption"] = json!(caption);
            }
            let label = match id {
                "recipient" => "填写收件人",
                "attachment" => "添加附件",
                _ => "",
            };
            shapes.push(json!({"targetId": id, "kind": kind, "caption": label, "rect": [left, top, w, h]}));
        }
        event["shapes"] = Value::Array(shapes);
        event
    }

    pub fn publish(&self, app: &AppHandle) -> Value {
        let state = self.state();
        for label in [HOST, TEST, BAR] {
            let _ = app.emit_to(label, "cua:state", &state);
        }
        if self.overlay_regions.is_empty() {
            let _ = app.emit_to(OVERLAY, "cua:annotation", self.annotation_for(app, OVERLAY));
        } else {
            for (label, _, _) in &self.overlay_regions {
                let _ = app.emit_to(label.as_str(), "cua:annotation", self.annotation_for(app, label));
            }
        }
        state
    }

    pub fn end(&mut self, app: &AppHandle) -> Value {
        if self.session.begin_end(self.session.version.session_id) {
            diagnostics::record(self.session.version, "end", &[]);
            self.live = None;
            self.bar_ready = false;
            self.candidates.clear();
            self.layout = None;
            self.visible = false;
            self.overlay_ready = false;
            self.ready_overlays.clear();
            self.overlay_regions.clear();
            self.publish(app);
            windows::close(app);
            self.session.finish_end();
        }
        self.publish(app)
    }
}

pub async fn end_archived(app: &AppHandle, archived: &[i64]) {
    let runtime = app.state::<Runtime>();
    let mut desktop = runtime.0.lock().await;
    if desktop.session.owner.is_some_and(|id| archived.contains(&id)) {
        desktop.end(app);
    }
}
