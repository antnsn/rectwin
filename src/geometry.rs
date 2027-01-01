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

    /// Whether `other` lies entirely within this rect.
    pub const fn contains(&self, other: Rect) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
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

    /// A share of the screen: `0 < num <= den`, with a sane denominator.
    pub const fn new(num: i32, den: i32) -> Option<Self> {
        if num >= 1 && num <= den && den <= 100 {
            Some(Self { num, den })
        } else {
            None
        }
    }

    /// "1/2", "2/3", ...
    pub fn parse(text: &str) -> Option<Self> {
        let (num, den) = text.trim().split_once('/')?;
        Self::new(num.trim().parse().ok()?, den.trim().parse().ok()?)
    }
}

impl std::fmt::Display for Fraction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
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

/// Where a snap puts the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Edge(Edge),
    Corner(Corner),
}

pub fn snap(work: Rect, target: Target, frac: Fraction) -> Rect {
    match target {
        Target::Edge(edge) => snap_edge(work, edge, frac),
        Target::Corner(corner) => snap_corner(work, corner, frac),
    }
}

/// Shrink `r` by `by` pixels on every side.
pub fn inset(r: Rect, by: i32) -> Rect {
    Rect::new(r.left + by, r.top + by, r.right - by, r.bottom - by)
}

/// Lay out with `place` so that `gap` pixels are left around the work area
/// and between neighbouring windows.
pub fn with_gap(work: Rect, gap: i32, place: impl FnOnce(Rect) -> Rect) -> Rect {
    if gap <= 0 {
        return place(work);
    }
    let outer = gap / 2;
    inset(place(inset(work, outer)), gap - outer)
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
    fn contains_needs_every_side() {
        assert!(WORK.contains(WORK));
        assert!(WORK.contains(inset(WORK, 1)));
        assert!(!inset(WORK, 1).contains(WORK));
        assert!(!WORK.contains(ODD));
        assert!(!snap_edge(WORK, Edge::Right, Fraction::HALF).contains(WORK));
    }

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
    fn fractions_parse_and_print() {
        assert_eq!(Fraction::parse("1/2"), Some(Fraction::HALF));
        assert_eq!(Fraction::parse(" 2 / 3 "), Some(Fraction::TWO_THIRDS));
        assert_eq!(Fraction::parse("3/4").unwrap().to_string(), "3/4");
        assert_eq!(Fraction::parse("1/1").unwrap().to_string(), "1/1");
        for bad in [
            "", "1", "0/2", "3/2", "-1/2", "1/0", "a/b", "1/2/3", "1/101",
        ] {
            assert_eq!(Fraction::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn snap_dispatches_on_target() {
        assert_eq!(
            snap(WORK, Target::Edge(Edge::Left), Fraction::HALF),
            snap_edge(WORK, Edge::Left, Fraction::HALF)
        );
        assert_eq!(
            snap(WORK, Target::Corner(Corner::TopRight), Fraction::ONE_THIRD),
            snap_corner(WORK, Corner::TopRight, Fraction::ONE_THIRD)
        );
        let quarter = Fraction::new(1, 4).unwrap();
        assert_eq!(
            snap(WORK, Target::Edge(Edge::Right), quarter),
            Rect::new(2880, 0, 3840, 2112)
        );
    }

    #[test]
    fn gap_is_uniform_around_and_between() {
        let work = Rect::new(0, 0, 1000, 600);
        let left = with_gap(work, 10, |w| snap_edge(w, Edge::Left, Fraction::HALF));
        let right = with_gap(work, 10, |w| snap_edge(w, Edge::Right, Fraction::HALF));
        assert_eq!(left, Rect::new(10, 10, 495, 590));
        assert_eq!(right, Rect::new(505, 10, 990, 590));
        assert_eq!(right.left - left.right, 10);
        // No gap: untouched.
        assert_eq!(
            with_gap(work, 0, |w| snap_edge(w, Edge::Left, Fraction::HALF)),
            Rect::new(0, 0, 500, 600)
        );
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
