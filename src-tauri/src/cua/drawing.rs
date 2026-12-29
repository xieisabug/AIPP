//! Model drawing primitives. Convert screenshot coordinates once, before projecting to each overlay.
use super::{capture::Transform, source::{Bounds, Source}, ui_tree};
use serde::Deserialize;

#[path = "draw_commands.rs"]
pub(super) mod commands;
use serde_json::{json, Value};

// Account for the JSON tree and overlay copies, not just the compact wire representation.
const DRAWING_BYTES: usize = 32 * 1024 * 1024;

fn retained_bytes(shape: &Value) -> usize {
    let points = shape["points"].as_array().map_or(0, Vec::len);
    let strings: usize = ["text", "caption", "color", "fill", "targetId"].iter()
        .map(|key| shape[*key].as_str().map_or(0, str::len)).sum();
    4096 + 256 * points + 4 * strings
}

#[derive(Deserialize)]
pub struct Mark {
    target: Option<String>,
    primary: Option<[f64; 2]>,
    caption: Option<String>,
    shapes: Option<Vec<Shape>>,
    pub summary: Option<String>,
}

#[derive(Deserialize, Default)]
struct Shape {
    #[serde(skip)]
    id: Option<String>,
    kind: String,
    target: Option<String>,
    rect: Option<[f64; 4]>,
    caption: Option<String>,
    points: Option<Vec<[f64; 2]>>,
    text: Option<String>,
    color: Option<String>,
    fill: Option<String>,
    width: Option<f64>,
    size: Option<f64>,
    opacity: Option<f64>,
}

pub struct AnnotateSpec {
    pub target: Option<String>,
    pub primary: Option<[i32; 2]>,
    pub caption: String,
    pub shapes: Vec<ShapeSpec>,
    pub bounds: Bounds,
}

pub struct ShapeSpec {
    id: Option<String>,
    pub kind: &'static str,
    target: Option<String>,
    rect: Option<[i32; 4]>,
    pub caption: String,
    points: Vec<[i32; 2]>,
    text: String,
    color: Option<String>,
    fill: Option<String>,
    width: f64,
    size: f64,
    opacity: f64,
}

fn color(raw: Option<String>) -> Option<String> {
    let value = raw?.trim().to_owned();
    // Only allow literal colors, never URL paints, CSS variables or external resources.
    if let Some(hex) = value.strip_prefix('#') {
        return (matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(value);
    }
    let valid = if let Some((name, args)) = value.split_once('(') {
        matches!(name.to_ascii_lowercase().as_str(), "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "lab" | "lch" | "oklab" | "oklch" | "color")
            && args.strip_suffix(')').is_some_and(|s| s.bytes().all(|c| c.is_ascii_alphanumeric() || b" .,%/+-".contains(&c)))
    } else {
        !value.is_empty() && value.bytes().all(|c| c.is_ascii_alphabetic())
    };
    valid.then_some(value)
}

impl Mark {
    pub fn project(self, map: Transform) -> AnnotateSpec {
        AnnotateSpec {
            target: self.target.filter(|t| !t.trim().is_empty()),
            primary: self.primary.and_then(|p| map.norm_point(p)),
            caption: self.caption.unwrap_or_default(),
            shapes: self.shapes.unwrap_or_default().into_iter()
                .filter_map(|shape| shape.project(map)).collect(),
            bounds: map.bounds,
        }
    }
}

impl Shape {
    fn project(self, map: Transform) -> Option<ShapeSpec> {
        let mut target = None;
        let mut points = Vec::new();
        let text = self.text.unwrap_or_default();
        let kind = self.kind.to_ascii_lowercase();
        let (kind, rect) = match kind.as_str() {
            "ellipse" | "circle" | "oval" | "rect" | "rectangle" | "box" => {
                let k = if matches!(kind.as_str(), "ellipse" | "circle" | "oval") { "ellipse" } else { "rect" };
                target = self.target.filter(|t| !t.trim().is_empty());
                let rect = self.rect.and_then(|r| map.norm_rect(r));
                if rect.is_none() && target.is_none() { return None; }
                (k, rect)
            }
            _ => {
                let raw = self.points?;
                let k = match (kind.as_str(), raw.len()) {
                    ("text", 1) if !text.trim().is_empty() => "text",
                    ("line", 2) => "line",
                    ("arrow", 2) => "arrow",
                    ("polyline", 2..) => "polyline",
                    ("path" | "curve" | "freehand", 2..) => "path",
                    ("polygon", 3..) => "polygon",
                    _ => return None,
                };
                points = raw.into_iter().map(|p| map.norm_point(p)).collect::<Option<Vec<_>>>()?;
                let [mut x, mut y] = points[0];
                let [mut right, mut bottom] = points[0];
                for &[px, py] in &points {
                    x = x.min(px);
                    y = y.min(py);
                    right = right.max(px);
                    bottom = bottom.max(py);
                }
                if k != "text" && x == right && y == bottom { return None; }
                (k, Some([x, y, right - x + 1, bottom - y + 1]))
            }
        };
        Some(ShapeSpec {
            id: self.id, kind, target, rect, text, points,
            caption: self.caption.unwrap_or_default(),
            color: color(self.color),
            fill: color(self.fill),
            width: self.width.unwrap_or(3.2).max(0.),
            size: self.size.unwrap_or(20.).max(0.),
            opacity: self.opacity.unwrap_or(1.).clamp(0., 1.),
        })
    }
}

impl ShapeSpec {
    pub fn resolve(self, source: &Source, bounds: Bounds) -> Option<Value> {
        let rect = self.target.as_deref()
            .and_then(|q| ui_tree::resolve_target(source, bounds, q, None, None).map(|n| n.rect))
            .or(self.rect).filter(|&[x, y, width, height]| {
                let area = Bounds { x, y, width, height };
                if source.window.is_some() {
                    source.covers([x, y, width, height])
                } else {
                    source.regions().any(|region| region.intersects(area))
                }
            })?;
        Some(json!({
            "kind": self.kind, "targetId": self.id, "caption": self.caption, "rect": rect,
            "points": self.points, "text": self.text, "color": self.color,
            "fill": self.fill, "width": self.width, "size": self.size, "opacity": self.opacity,
        }))
    }
}

#[derive(Default)]
pub struct Drawing {
    pub shapes: Vec<Value>,
    next_id: u64,
    bounds: Option<Bounds>,
    pub pending: tokio_util::sync::CancellationToken,
}

impl Drawing {
    pub fn snapshot(&self) -> Self {
        Self { shapes: self.shapes.clone(), next_id: self.next_id, bounds: self.bounds, pending: Default::default() }
    }

    // Keep the same relative position when a shared window moves or resizes.
    pub fn align(&mut self, bounds: Bounds) -> bool {
        let Some(old) = self.bounds.replace(bounds) else { return false };
        if old == bounds { return false; }
        self.pending.cancel();
        self.pending = Default::default();
        let axis = |v: i32, from: i32, to: i32, before: i32, after: i32| {
            to + ((v - from) as f64 * after as f64 / before as f64).round() as i32
        };
        let x = |v| axis(v, old.x, bounds.x, old.width, bounds.width);
        let y = |v| axis(v, old.y, bounds.y, old.height, bounds.height);
        let right = bounds.x + bounds.width - 1;
        let bottom = bounds.y + bounds.height - 1;
        for shape in &mut self.shapes {
            let [l, t, w, h] = std::array::from_fn(|i| shape["rect"][i].as_i64().unwrap_or_default() as i32);
            let left = x(l).min(right);
            let top = y(t).min(bottom);
            shape["rect"] = json!([left, top, (x(l+w)-left).max(1), (y(t+h)-top).max(1)]);
            if let Some(points) = shape["points"].as_array_mut() {
                for p in points {
                    let px = p[0].as_i64().unwrap_or_default() as i32;
                    let py = p[1].as_i64().unwrap_or_default() as i32;
                    *p = json!([x(px).min(right), y(py).min(bottom)]);
                }
            }
        }
        true
    }

    pub fn append(&mut self, mut shapes: Vec<Value>) -> Result<(), &'static str> {
        // Stage replacements before touching the canvas. Even a failed edit keeps the old artwork.
        let mut next_id = self.next_id;
        let mut used: usize = self.shapes.iter().map(retained_bytes).sum();
        let mut edits = Vec::new();
        for (order, mut shape) in shapes.drain(..).enumerate() {
            let index = if let Some(id) = shape["targetId"].as_str() {
                self.shapes.iter().position(|old| old["targetId"] == id)
            } else {
                loop {
                    next_id += 1;
                    let id = next_id.to_string();
                    if !self.shapes.iter().any(|old| old["targetId"] == id) {
                        shape["targetId"] = json!(id);
                        break;
                    }
                }
                None
            };
            if let Some(i) = index {
                used -= retained_bytes(&self.shapes[i]);
                shape["order"] = self.shapes[i]["order"].clone();
            } else {
                shape["order"] = json!(order);
            }
            used += retained_bytes(&shape);
            if used > DRAWING_BYTES { return Err("标注内存不足，请清空绘图"); }
            edits.push((index, shape));
        }
        self.shapes.try_reserve(edits.len()).map_err(|_| "标注内存不足，请清空绘图")?;
        self.next_id = next_id;
        for (index, shape) in edits {
            match index {
                Some(i) => self.shapes[i] = shape,
                None => self.shapes.push(shape),
            }
        }
        Ok(())
    }

    // Editable geometry also works as a fallback if the SVG preview is not available.
    pub fn reference(&self, map: Transform) -> Vec<Value> {
        self.shapes.iter().rev().map(|shape| {
            let r = &shape["rect"];
            let [x, y, w, h] = std::array::from_fn(|i| r[i].as_i64().unwrap_or_default() as i32);
            let title = if shape["kind"] == "text" { &shape["text"] } else { &shape["caption"] };
            json!([shape["kind"], map.normalized([x, y]), map.normalized([x + w, y + h]),
                shape["color"], title, shape["targetId"], shape["fill"],
                shape["points"].as_array().into_iter().flatten().filter_map(|p| {
                    Some(map.normalized([p[0].as_i64()? as i32, p[1].as_i64()? as i32]))
                }).collect::<Vec<_>>()])
        }).collect()
    }

    pub fn clear(&mut self) {
        self.shapes.clear();
        self.pending.cancel();
        self.pending = Default::default();
    }
}
