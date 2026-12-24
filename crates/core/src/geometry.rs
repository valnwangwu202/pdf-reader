//! Conversion from raw PDF user space to view space.

use crate::pdfium::{Page, UserRect};
use crate::types::Rect;

/// Everything needed to map a page's raw coordinates onto the page as displayed.
#[derive(Debug, Clone, Copy)]
pub struct PageGeometry {
    /// Left and bottom edge of the visible page box in user space.
    left: f32,
    bottom: f32,
    /// Size of the visible page box before rotation.
    box_w: f32,
    box_h: f32,
    /// Clockwise quarter turns applied when the page is displayed.
    turns: u8,
    /// Displayed size in points.
    #[allow(dead_code)]
    pub view_w: f32,
    #[allow(dead_code)]
    pub view_h: f32,
}

impl PageGeometry {
    /// Clockwise quarter turns the page is shown with.
    pub fn turns(&self) -> u8 {
        self.turns
    }

    #[cfg(test)]
    pub fn new(left: f32, bottom: f32, box_w: f32, box_h: f32, turns: u8) -> Self {
        let turns = turns % 4;
        let (view_w, view_h) = if turns % 2 == 0 {
            (box_w, box_h)
        } else {
            (box_h, box_w)
        };
        PageGeometry {
            left,
            bottom,
            box_w,
            box_h,
            turns,
            view_w,
            view_h,
        }
    }

    pub fn of(page: &Page) -> Self {
        let turns = page.turns();
        let (view_w, view_h) = page.size();
        let (box_w, box_h) = if turns % 2 == 0 {
            (view_w, view_h)
        } else {
            (view_h, view_w)
        };
        // The visible box is the crop box clipped to the media box. If the file does not
        // give one that matches the page size, fall back to an origin at zero.
        let (left, bottom) = match page.bounding_box() {
            Some(b)
                if (b.right - b.left - box_w).abs() < 0.5
                    && (b.top - b.bottom - box_h).abs() < 0.5 =>
            {
                (b.left, b.bottom)
            }
            _ => (0.0, 0.0),
        };
        PageGeometry {
            left,
            bottom,
            box_w,
            box_h,
            turns,
            view_w,
            view_h,
        }
    }

    /// Maps a point in user space to view space.
    pub fn to_view(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x - self.left, y - self.bottom);
        match self.turns {
            0 => (x, self.box_h - y),
            1 => (y, x),
            2 => (self.box_w - x, y),
            _ => (self.box_h - y, self.box_w - x),
        }
    }

    /// Maps a point in view space back to user space.
    pub fn to_user(&self, vx: f32, vy: f32) -> (f32, f32) {
        let (x, y) = match self.turns {
            0 => (vx, self.box_h - vy),
            1 => (vy, vx),
            2 => (self.box_w - vx, vy),
            _ => (self.box_w - vy, self.box_h - vx),
        };
        (x + self.left, y + self.bottom)
    }

    /// The matrix that places upright text with its baseline starting at a view-space
    /// point, so it reads left to right on screen whatever the page rotation.
    pub fn text_matrix(&self, vx: f32, vy: f32) -> [f32; 6] {
        let (ox, oy) = self.to_user(vx, vy);
        let (rx, ry) = self.to_user(vx + 1.0, vy);
        let (ux, uy) = self.to_user(vx, vy - 1.0);
        [rx - ox, ry - oy, ux - ox, uy - oy, ox, oy]
    }

    pub fn rect_to_view(&self, r: &UserRect) -> Rect {
        let (x1, y1) = self.to_view(r.left, r.bottom);
        let (x2, y2) = self.to_view(r.right, r.top);
        Rect {
            x: x1.min(x2),
            y: y1.min(y2),
            w: (x1 - x2).abs(),
            h: (y1 - y2).abs(),
        }
    }

    pub fn rect_to_user(&self, r: &Rect) -> UserRect {
        let (x1, y1) = self.to_user(r.x, r.y);
        let (x2, y2) = self.to_user(r.x + r.w, r.y + r.h);
        UserRect {
            left: x1.min(x2),
            right: x1.max(x2),
            bottom: y1.min(y2),
            top: y1.max(y2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_in_every_rotation() {
        for turns in 0..4 {
            let g = PageGeometry::new(10.0, 20.0, 600.0, 800.0, turns);
            for &(x, y) in &[(10.0, 20.0), (610.0, 820.0), (123.0, 456.0)] {
                let (vx, vy) = g.to_view(x, y);
                assert!(vx >= -0.01 && vx <= g.view_w + 0.01, "turns {turns}");
                assert!(vy >= -0.01 && vy <= g.view_h + 0.01, "turns {turns}");
                let (ux, uy) = g.to_user(vx, vy);
                assert!(
                    (ux - x).abs() < 0.001 && (uy - y).abs() < 0.001,
                    "turns {turns}"
                );
            }
        }
    }

    #[test]
    fn corners_land_where_a_reader_expects() {
        // Unrotated: the bottom-left of the page is the bottom-left of the view.
        let g = PageGeometry::new(0.0, 0.0, 600.0, 800.0, 0);
        assert_eq!(g.to_view(0.0, 0.0), (0.0, 800.0));
        // Turned a quarter clockwise: the page's bottom-left ends up top-left.
        let g = PageGeometry::new(0.0, 0.0, 600.0, 800.0, 1);
        assert_eq!(g.to_view(0.0, 0.0), (0.0, 0.0));
        assert_eq!(g.to_view(0.0, 800.0), (800.0, 0.0));
        // Upside down: bottom-left ends up top-right.
        let g = PageGeometry::new(0.0, 0.0, 600.0, 800.0, 2);
        assert_eq!(g.to_view(0.0, 0.0), (600.0, 0.0));
        // Turned a quarter anticlockwise: bottom-left ends up bottom-right.
        let g = PageGeometry::new(0.0, 0.0, 600.0, 800.0, 3);
        assert_eq!(g.to_view(0.0, 0.0), (800.0, 600.0));
    }
}
