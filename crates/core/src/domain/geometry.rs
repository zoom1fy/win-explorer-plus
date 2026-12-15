use serde::{Deserialize, Serialize};

use super::DomainError;

/// Rectangle in physical (screen) pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl PixelRect {
    /// Creates a rectangle. Width and height must be strictly positive.
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Result<Self, DomainError> {
        if w <= 0 || h <= 0 {
            return Err(DomainError::InvalidRect);
        }
        Ok(Self { x, y, w, h })
    }

    /// Right edge (exclusive).
    pub const fn right(self) -> i32 {
        self.x.saturating_add(self.w)
    }

    /// Bottom edge (exclusive).
    pub const fn bottom(self) -> i32 {
        self.y.saturating_add(self.h)
    }

    /// Fits the rectangle into `area`, keeping it fully visible.
    ///
    /// Width and height are shrunk when the area is smaller; the position is
    /// clamped so that the rectangle never leaves the area.
    pub fn clamp_to(self, area: Self) -> Self {
        if area.w <= 0 || area.h <= 0 {
            return self;
        }
        let w = self.w.min(area.w).max(1);
        let h = self.h.min(area.h).max(1);
        let max_x = area.right().saturating_sub(w).max(area.x);
        let max_y = area.bottom().saturating_sub(h).max(area.y);
        Self {
            x: self.x.clamp(area.x, max_x),
            y: self.y.clamp(area.y, max_y),
            w,
            h,
        }
    }

    /// Area of the intersection with `other`, in square pixels.
    pub fn intersection_area(self, other: Self) -> i64 {
        let left = self.x.max(other.x) as i64;
        let top = self.y.max(other.y) as i64;
        let right = self.right().min(other.right()) as i64;
        let bottom = self.bottom().min(other.bottom()) as i64;
        let w = (right - left).max(0);
        let h = (bottom - top).max(0);
        w * h
    }
}

/// Identifier of a monitor, as reported by the operating system
/// (for example `\\.\DISPLAY1`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MonitorId(String);

impl MonitorId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One monitor with its usable area (excluding the taskbar).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: MonitorId,
    pub work_area: PixelRect,
    pub dpi: u32,
    pub primary: bool,
}

/// Monitors available at planning time.
///
/// Passed into the planner explicitly so planning stays a pure function.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub monitors: Vec<MonitorInfo>,
}

impl Environment {
    pub fn primary(&self) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| self.monitors.first())
    }

    pub fn find(&self, id: &MonitorId) -> Option<&MonitorInfo> {
        self.monitors.iter().find(|m| &m.id == id)
    }

    /// Monitor with the largest overlap with `rect`, if any.
    pub fn monitor_for(&self, rect: PixelRect) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .map(|m| (m, m.work_area.intersection_area(rect)))
            .filter(|(_, area)| *area > 0)
            .max_by_key(|(_, area)| *area)
            .map(|(m, _)| m)
    }
}

/// How a window is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    #[default]
    Normal,
    Maximized,
    Minimized,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> PixelRect {
        PixelRect::new(x, y, w, h).expect("valid rect")
    }

    #[test]
    fn rejects_non_positive_size() {
        assert!(PixelRect::new(0, 0, 0, 100).is_err());
        assert!(PixelRect::new(0, 0, 100, -1).is_err());
    }

    #[test]
    fn clamps_into_area() {
        let area = rect(0, 0, 1920, 1080);
        assert_eq!(
            rect(-500, -500, 800, 600).clamp_to(area),
            rect(0, 0, 800, 600)
        );
        assert_eq!(
            rect(1800, 1000, 800, 600).clamp_to(area),
            rect(1120, 480, 800, 600)
        );
        assert_eq!(
            rect(10, 10, 4000, 3000).clamp_to(area),
            rect(0, 0, 1920, 1080)
        );
    }

    #[test]
    fn computes_intersection() {
        let a = rect(0, 0, 100, 100);
        assert_eq!(a.intersection_area(rect(50, 50, 100, 100)), 2500);
        assert_eq!(a.intersection_area(rect(200, 200, 10, 10)), 0);
    }

    #[test]
    fn picks_monitor_with_largest_overlap() {
        let env = Environment {
            monitors: vec![
                MonitorInfo {
                    id: MonitorId::new("A"),
                    work_area: rect(0, 0, 1920, 1080),
                    dpi: 96,
                    primary: true,
                },
                MonitorInfo {
                    id: MonitorId::new("B"),
                    work_area: rect(1920, 0, 1920, 1080),
                    dpi: 144,
                    primary: false,
                },
            ],
        };
        assert_eq!(
            env.monitor_for(rect(1900, 100, 400, 300))
                .map(|m| m.id.as_str()),
            Some("B")
        );
        assert_eq!(
            env.monitor_for(rect(100, 100, 400, 300))
                .map(|m| m.id.as_str()),
            Some("A")
        );
        assert!(env.monitor_for(rect(5000, 5000, 10, 10)).is_none());
    }
}
