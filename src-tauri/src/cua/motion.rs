use super::{review_required, ActSpec, Focus, Frame, Kind, Transform};
use crate::cua::action::{is_sensitive, Surface};
use std::time::{Duration, Instant};

const RETRY_WINDOW: Duration = Duration::from_secs(8);
const MAX_POINT_DRIFT: u32 = 16;
const MAX_NEW_TILES: u32 = 8;

#[derive(Clone)]
pub(super) struct Target {
    surface: Surface,
    focus: Focus,
    kind: Kind,
    name: String,
    requested: Option<String>,
    point: [i32; 2],
}

impl Target {
    pub(super) fn eligible(spec: &ActSpec) -> bool {
        spec.point.is_some() && spec.action.to.is_none() && matches!(spec.action.kind,
            Kind::Click | Kind::Move | Kind::ScrollUp | Kind::ScrollDown | Kind::ScrollLeft | Kind::ScrollRight)
    }

    pub(super) fn new(spec: &ActSpec, point: [i32; 2], surface: Option<Surface>, name: &str, aipp: bool) -> Option<Self> {
        let focus = spec.focus?;
        let kind = spec.action.kind;
        let surface = surface?;
        if !Self::eligible(spec) || focus.window == 0 || aipp || surface.pid == std::process::id()
            || surface.window == 0 || surface.pid == 0 || !surface.bounds.contains(point[0], point[1])
            || [name, spec.target.as_deref().unwrap_or_default()].iter().any(|label|
                is_sensitive(&spec.action, label) || review_required(kind, label)) {
            return None;
        }
        Some(Self { surface, focus, kind, name: name.to_owned(), requested: spec.target.clone(), point })
    }

    fn matches(&self, other: &Self) -> bool {
        self.surface == other.surface && self.focus == other.focus && self.kind == other.kind
            && self.name == other.name && self.requested == other.requested
            && self.point.iter().zip(other.point).all(|(old, new)| old.abs_diff(new) <= MAX_POINT_DRIFT)
    }
}

pub(crate) struct Change {
    target: Target,
    transform: Transform,
    sampled: Instant,
    mask: u128,
}

#[derive(Default)]
pub(crate) struct Motion {
    pub previous: Option<Change>,
    pub next: Option<Change>,
    pub pinned: bool,
}

impl Motion {
    pub(super) fn repeats(&self, target: &Target, plan: &Frame) -> bool {
        self.previous.as_ref().is_some_and(|old| old.transform == plan.transform
            && plan.sampled >= old.sampled && old.sampled.elapsed() <= RETRY_WINDOW
            && old.target.matches(target))
    }

    pub(super) fn pin(&mut self, target: &Target, plan: &Frame, live: &Frame) -> bool {
        if !live.after_at(target.point, plan.sampled) || live.sampled.elapsed() > RETRY_WINDOW { return false; }
        let Some(mask) = plan.motion_map(live) else { return false };
        if self.repeats(target, plan) && self.previous.as_ref().is_some_and(|old| (mask & !old.mask).count_ones() <= MAX_NEW_TILES) {
            self.pinned = true;
            return true;
        }
        if self.pinned { return false; }
        self.next = Some(Change { target: target.clone(), transform: plan.transform, sampled: live.sampled, mask });
        false
    }
}

pub(super) fn accepts_point(plan: &Frame, live: &Frame, point: [i32; 2],
    motion: Option<&mut Motion>, target: Option<&Target>) -> bool {
    if !motion.as_ref().is_some_and(|retry| retry.pinned) && plan.stable_at(live, point) {
        return true;
    }
    motion.zip(target).is_some_and(|(retry, candidate)| retry.pin(candidate, plan, live))
}

#[cfg(test)]
#[path = "motion_tests.rs"]
mod tests;
