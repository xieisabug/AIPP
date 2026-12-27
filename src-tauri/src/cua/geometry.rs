#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub origin: [i32; 2],
    pub size: [u32; 2],
    pub scale: f64,
}

impl Viewport {
    /// Convert both bounds before clipping. A partially hidden test control cannot be a target.
    pub fn target(&self, rect: [f64; 4]) -> Option<[f64; 4]> {
        let [x, y, w, h] = rect;
        let left = x * self.scale;
        let top = y * self.scale;
        let right = (x + w) * self.scale;
        let bottom = (y + h) * self.scale;
        if !rect.iter().all(|value| value.is_finite())
            || left < 0.0 || top < 0.0 || right <= left || bottom <= top
            || right > f64::from(self.size[0]) + 0.5 || bottom > f64::from(self.size[1]) + 0.5
        {
            return None;
        }
        Some([
            left + f64::from(self.origin[0]),
            top + f64::from(self.origin[1]),
            right - left,
            bottom - top,
        ])
    }

    /// Center every size independently, including intermediate animation widths.
    pub fn bar(&self, width: f64) -> Result<[i32; 4], String> {
        if !width.is_finite() || width < 56.0 {
            return Err("悬浮条宽度超出范围".into());
        }
        let [screen_width, screen_height] = self.size.map(f64::from);
        let w = (width * self.scale).min(screen_width - 24.0 * self.scale).round();
        let h = (56.0 * self.scale).round();
        let gap = (screen_height * 0.031).clamp(12.0 * self.scale, 35.0 * self.scale).round();
        if w < h || h + gap > screen_height {
            return Err("显示器工作区不足以显示悬浮条".into());
        }
        Ok([
            self.origin[0] + ((screen_width - w) / 2.0).floor() as i32,
            self.origin[1] + (screen_height - h - gap) as i32,
            w as i32,
            h as i32,
        ])
    }
}

#[cfg(test)]
#[path = "geometry_tests.rs"]
mod tests;
