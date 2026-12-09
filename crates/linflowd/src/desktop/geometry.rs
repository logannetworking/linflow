// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Desktop geometry: outer-edge tests, normalization and placement targets (spec §6.3, §6.7, §6.8).

use linflow_proto::packets::Edge;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    fn right(&self) -> i32 {
        self.x + self.w - 1
    }
    fn bottom(&self) -> i32 {
        self.y + self.h - 1
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screens(pub Vec<Rect>);

impl Screens {
    fn any_contains(&self, x: i32, y: i32) -> bool {
        self.0.iter().any(|r| r.contains(x, y))
    }

    /// Bounding box of the whole desktop (the reference rectangle, §6.3 recommendation).
    pub fn bbox(&self) -> Option<Rect> {
        let x0 = self.0.iter().map(|r| r.x).min()?;
        let y0 = self.0.iter().map(|r| r.y).min()?;
        let x1 = self.0.iter().map(|r| r.x + r.w).max()?;
        let y1 = self.0.iter().map(|r| r.y + r.h).max()?;
        Some(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    /// Is (x, y) on an OUTER desktop edge facing `edge`? Seams between monitors do not count.
    pub fn on_outer_edge(&self, x: i32, y: i32, edge: Edge) -> bool {
        let Some(s) = self.0.iter().find(|r| r.contains(x, y)) else {
            return false;
        };
        match edge {
            Edge::Left => x <= s.x && !self.any_contains(s.x - 1, y),
            Edge::Right => x >= s.right() && !self.any_contains(s.right() + 1, y),
            Edge::Top => y <= s.y && !self.any_contains(x, s.y - 1),
            Edge::Bottom => y >= s.bottom() && !self.any_contains(x, s.bottom() + 1),
        }
    }

    /// Normalized position along `edge` for (x, y), over the bounding box (§6.3).
    pub fn normalize(&self, x: i32, y: i32, edge: Edge) -> Option<f32> {
        let b = self.bbox()?;
        let v = match edge {
            Edge::Left | Edge::Right => (y - b.y) as f32 / (b.h.max(1) as f32),
            Edge::Top | Edge::Bottom => (x - b.x) as f32 / (b.w.max(1) as f32),
        };
        Some(v.clamp(0.0, 1.0))
    }

    /// Where to place the cursor entering at `edge`, `position` along it, `inset` px inward.
    /// Maps over the bounding box, then moves to the nearest visible pixel of that edge (§6.3).
    pub fn entry_point(&self, edge: Edge, position: f32, inset: i32) -> Option<(i32, i32)> {
        let b = self.bbox()?;
        let along =
            |start: i32, len: i32| start + ((position * len as f32) as i32).clamp(0, len - 1);
        // Candidate screens whose side forms part of the outer edge.
        let mut best: Option<(i64, (i32, i32))> = None;
        for s in &self.0 {
            let (px, py) = match edge {
                Edge::Left | Edge::Right => {
                    let y = along(b.y, b.h).clamp(s.y, s.bottom());
                    let x = if edge == Edge::Left { s.x } else { s.right() };
                    (x, y)
                }
                Edge::Top | Edge::Bottom => {
                    let x = along(b.x, b.w).clamp(s.x, s.right());
                    let y = if edge == Edge::Top { s.y } else { s.bottom() };
                    (x, y)
                }
            };
            if !self.on_outer_edge(px, py, edge) {
                continue;
            }
            let (ix, iy) = (along(b.x, b.w), along(b.y, b.h));
            let dist = match edge {
                Edge::Left | Edge::Right => (i64::from(py) - i64::from(iy)).abs(),
                Edge::Top | Edge::Bottom => (i64::from(px) - i64::from(ix)).abs(),
            };
            let inward = match edge {
                Edge::Left => (px + inset, py),
                Edge::Right => (px - inset, py),
                Edge::Top => (px, py + inset),
                Edge::Bottom => (px, py - inset),
            };
            if best.is_none_or(|(d, _)| dist < d) {
                best = Some((dist, inward));
            }
        }
        best.map(|(_, p)| p)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn two_side_by_side() -> Screens {
        // 1920x1080 at left, 2560x1440 at right, top-aligned.
        Screens(vec![
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            Rect {
                x: 1920,
                y: 0,
                w: 2560,
                h: 1440,
            },
        ])
    }

    #[test]
    fn seams_are_not_outer_edges() {
        let s = two_side_by_side();
        assert!(s.on_outer_edge(0, 500, Edge::Left));
        assert!(!s.on_outer_edge(1919, 500, Edge::Right)); // seam
        assert!(!s.on_outer_edge(1920, 500, Edge::Left)); // seam
        assert!(s.on_outer_edge(4479, 500, Edge::Right));
        assert!(s.on_outer_edge(100, 0, Edge::Top));
        assert!(s.on_outer_edge(100, 1079, Edge::Bottom)); // short monitor's bottom is outer
        assert!(!s.on_outer_edge(100, 500, Edge::Bottom));
    }

    #[test]
    fn normalize_and_entry_round_trip() {
        let s = two_side_by_side();
        assert_eq!(s.normalize(4479, 720, Edge::Right), Some(0.5));
        assert_eq!(s.entry_point(Edge::Right, 0.5, 2), Some((4477, 720)));
        // y = 1296 is below the short monitor, where the tall monitor's left side is exposed
        // and therefore an outer edge too.
        assert_eq!(s.entry_point(Edge::Left, 0.9, 2), Some((1922, 1296)));
        assert!(s.on_outer_edge(1920, 1296, Edge::Left));
        assert_eq!(s.entry_point(Edge::Left, 0.0, 2), Some((2, 0)));
    }
}
