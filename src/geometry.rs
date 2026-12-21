//! Pure window geometry. No Win32 calls: everything here is unit tested.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fraction {
    num: i32,
    den: i32,
}

impl Fraction {
    pub const HALF: Self = Self { num: 1, den: 2 };
    pub const TWO_THIRDS: Self = Self { num: 2, den: 3 };
    pub const ONE_THIRD: Self = Self { num: 1, den: 3 };

    /// The order repeated presses of one hotkey walk through.
    pub const CYCLE: [Self; 3] = [Self::HALF, Self::TWO_THIRDS, Self::ONE_THIRD];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// `frac` of `len`, anchored at `start`.
fn leading(start: i32, len: i32, frac: Fraction) -> (i32, i32) {
    (start, start + len * frac.num / frac.den)
}

/// `frac` of `len`, anchored at the far end. The split point is computed the
/// same way as in `leading`, so a leading ⅓ and a trailing ⅔ share one edge
/// with no gap or overlap whatever the length is.
fn trailing(start: i32, len: i32, frac: Fraction) -> (i32, i32) {
    (start + len * (frac.den - frac.num) / frac.den, start + len)
}

pub fn snap_edge(work: Rect, edge: Edge, frac: Fraction) -> Rect {
    let (mut x, mut y) = ((work.left, work.right), (work.top, work.bottom));
    match edge {
        Edge::Left => x = leading(work.left, work.width(), frac),
        Edge::Right => x = trailing(work.left, work.width(), frac),
        Edge::Top => y = leading(work.top, work.height(), frac),
        Edge::Bottom => y = trailing(work.top, work.height(), frac),
    }
    Rect::new(x.0, y.0, x.1, y.1)
}

/// Corners are always half the height; `frac` is the width.
pub fn snap_corner(work: Rect, corner: Corner, frac: Fraction) -> Rect {
    let (left, top) = match corner {
        Corner::TopLeft => (true, true),
        Corner::TopRight => (false, true),
        Corner::BottomLeft => (true, false),
        Corner::BottomRight => (false, false),
    };
    let x = if left {
        leading(work.left, work.width(), frac)
    } else {
        trailing(work.left, work.width(), frac)
    };
    let y = if top {
        leading(work.top, work.height(), Fraction::HALF)
    } else {
        trailing(work.top, work.height(), Fraction::HALF)
    };
    Rect::new(x.0, y.0, x.1, y.1)
}

/// Centre `cur` in `work`, keeping its size (shrunk to fit if it is larger).
pub fn center(work: Rect, cur: Rect) -> Rect {
    let w = cur.width().min(work.width());
    let h = cur.height().min(work.height());
    let left = work.left + (work.width() - w) / 2;
    let top = work.top + (work.height() - h) / 2;
    Rect::new(left, top, left + w, top + h)
}

/// Windows 10/11 windows have invisible resize borders: `rect` (GetWindowRect)
/// is larger than `frame` (what is drawn). Return the outer rect that makes
/// the visible frame land exactly on `target`.
pub fn outer_rect(target: Rect, rect: Rect, frame: Rect) -> Rect {
    Rect::new(
        target.left - (frame.left - rect.left),
        target.top - (frame.top - rect.top),
        target.right + (rect.right - frame.right),
        target.bottom + (rect.bottom - frame.bottom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect::new(0, 0, 3840, 2112);
    // Second monitor to the left, taskbar on top, sizes not divisible by 2 or 3.
    const ODD: Rect = Rect::new(-1921, 48, -2, 1079);

    #[test]
    fn edges_on_primary() {
        assert_eq!(
            snap_edge(WORK, Edge::Left, Fraction::HALF),
            Rect::new(0, 0, 1920, 2112)
        );
        assert_eq!(
            snap_edge(WORK, Edge::Right, Fraction::TWO_THIRDS),
            Rect::new(1280, 0, 3840, 2112)
        );
        assert_eq!(
            snap_edge(WORK, Edge::Top, Fraction::ONE_THIRD),
            Rect::new(0, 0, 3840, 704)
        );
        assert_eq!(
            snap_edge(WORK, Edge::Bottom, Fraction::HALF),
            Rect::new(0, 1056, 3840, 2112)
        );
    }

    #[test]
    fn complementary_snaps_tile_without_gap() {
        let pairs = [
            (Fraction::HALF, Fraction::HALF),
            (Fraction::ONE_THIRD, Fraction::TWO_THIRDS),
            (Fraction::TWO_THIRDS, Fraction::ONE_THIRD),
        ];
        for work in [WORK, ODD] {
            for (a, b) in pairs {
                let l = snap_edge(work, Edge::Left, a);
                let r = snap_edge(work, Edge::Right, b);
                assert_eq!(l.right, r.left, "{work:?} {a:?}/{b:?}");
                assert_eq!((l.left, r.right), (work.left, work.right));

                let t = snap_edge(work, Edge::Top, a);
                let bt = snap_edge(work, Edge::Bottom, b);
                assert_eq!(t.bottom, bt.top, "{work:?} {a:?}/{b:?}");
                assert_eq!((t.top, bt.bottom), (work.top, work.bottom));
            }
        }
    }

    #[test]
    fn corners_are_half_height() {
        assert_eq!(
            snap_corner(WORK, Corner::TopLeft, Fraction::HALF),
            Rect::new(0, 0, 1920, 1056)
        );
        assert_eq!(
            snap_corner(WORK, Corner::TopRight, Fraction::ONE_THIRD),
            Rect::new(2560, 0, 3840, 1056)
        );
        assert_eq!(
            snap_corner(WORK, Corner::BottomLeft, Fraction::TWO_THIRDS),
            Rect::new(0, 1056, 2560, 2112)
        );
        assert_eq!(
            snap_corner(WORK, Corner::BottomRight, Fraction::HALF),
            Rect::new(1920, 1056, 3840, 2112)
        );
    }

    #[test]
    fn corners_meet_edges_on_odd_monitor() {
        let tl = snap_corner(ODD, Corner::TopLeft, Fraction::ONE_THIRD);
        let tr = snap_corner(ODD, Corner::TopRight, Fraction::TWO_THIRDS);
        let bl = snap_corner(ODD, Corner::BottomLeft, Fraction::ONE_THIRD);
        assert_eq!(tl.right, tr.left);
        assert_eq!(tl.bottom, bl.top);
        assert_eq!((tl.left, tl.top), (ODD.left, ODD.top));
        assert_eq!((tr.right, bl.bottom), (ODD.right, ODD.bottom));
    }

    #[test]
    fn center_keeps_size_and_is_stable() {
        let cur = Rect::new(10, 10, 810, 610);
        let c = center(WORK, cur);
        assert_eq!(c, Rect::new(1520, 756, 2320, 1356));
        assert_eq!(center(WORK, c), c);
        let odd = center(ODD, Rect::new(0, 0, 800, 600));
        assert_eq!((odd.width(), odd.height()), (800, 600));
        assert_eq!(center(ODD, odd), odd);
    }

    #[test]
    fn center_shrinks_oversized_window() {
        let c = center(ODD, Rect::new(0, 0, 5000, 5000));
        assert_eq!(c, ODD);
    }

    #[test]
    fn outer_rect_adds_invisible_borders() {
        // Typical Windows 11 window: 7 px invisible left/right/bottom, 0 top.
        let rect = Rect::new(93, 100, 507, 407);
        let frame = Rect::new(100, 100, 500, 400);
        let target = Rect::new(0, 0, 1920, 2112);
        assert_eq!(
            outer_rect(target, rect, frame),
            Rect::new(-7, 0, 1927, 2119)
        );
        // No invisible borders: unchanged.
        assert_eq!(outer_rect(target, frame, frame), target);
    }
}
