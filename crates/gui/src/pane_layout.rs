//! Where the panes of one tab sit: the split tree, draggable borders and the
//! snap targets used while a pane is being moved with the mouse.

use egui::{Pos2, Rect};

/// Space between two panes; the border is dragged by it.
pub(crate) const GAP: f32 = 6.0;
const MIN_PANE: egui::Vec2 = egui::vec2(150.0, 90.0);
/// How close to the edge of the whole tab a pane has to be dropped to take that side.
const OUTER_EDGE: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxis { Right, Down }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side { Left, Right, Top, Bottom }

impl Side {
    fn axis(self) -> SplitAxis {
        match self {
            Self::Left | Self::Right => SplitAxis::Right,
            Self::Top | Self::Bottom => SplitAxis::Down,
        }
    }

    fn first(self) -> bool { matches!(self, Self::Left | Self::Top) }

    fn half(self, rect: Rect) -> Rect {
        let c = rect.center();
        match self {
            Self::Left => Rect::from_min_max(rect.min, egui::pos2(c.x, rect.max.y)),
            Self::Right => Rect::from_min_max(egui::pos2(c.x, rect.min.y), rect.max),
            Self::Top => Rect::from_min_max(rect.min, egui::pos2(rect.max.x, c.y)),
            Self::Bottom => Rect::from_min_max(egui::pos2(rect.min.x, c.y), rect.max),
        }
    }

    /// The side `pos` is nearest to, measured in fractions of the rectangle.
    fn nearest(rect: Rect, pos: Pos2) -> (Self, f32) {
        let x = (pos.x - rect.min.x) / rect.width().max(1.0);
        let y = (pos.y - rect.min.y) / rect.height().max(1.0);
        [(Self::Left, x), (Self::Right, 1.0 - x), (Self::Top, y), (Self::Bottom, 1.0 - y)]
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
    }
}

/// What happens when the pane being moved is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drop {
    /// Take a whole side of the tab.
    Edge(Side),
    /// Share the space of another pane.
    Beside(u64, Side),
    /// Trade places with another pane.
    Swap(u64),
}

#[derive(Debug)]
pub(crate) enum PaneLayout {
    Pane(u64),
    Split { axis: SplitAxis, ratio: f32, a: Box<PaneLayout>, b: Box<PaneLayout> },
}

pub(crate) struct Divider {
    path: Vec<bool>,
    pub axis: SplitAxis,
    pub rect: Rect,
    area: Rect,
    min: (f32, f32),
}

impl Divider {
    /// The share of the first side when the border is dragged to `pos`.
    pub fn ratio_at(&self, pos: Pos2) -> f32 {
        let (start, span, at) = match self.axis {
            SplitAxis::Right => (self.area.min.x, self.area.width(), pos.x),
            SplitAxis::Down => (self.area.min.y, self.area.height(), pos.y),
        };
        let room = (span - GAP).max(1.0);
        fit(at - start - GAP / 2.0, room, self.min) / room
    }

    pub fn id(&self, parent: egui::Id) -> egui::Id { parent.with(("pane-border", &self.path)) }
}

fn fit(first: f32, room: f32, (a, b): (f32, f32)) -> f32 {
    if a + b >= room { room * a / (a + b) } else { first.clamp(a, room - b) }
}

impl PaneLayout {
    fn pair(axis: SplitAxis, a: Self, b: Self) -> Self {
        Self::Split { axis, ratio: 0.5, a: Box::new(a), b: Box::new(b) }
    }

    pub fn split(&mut self, target: u64, new_id: u64, axis: SplitAxis) -> bool {
        self.insert(target, new_id, if axis == SplitAxis::Right { Side::Right } else { Side::Bottom })
    }

    fn insert(&mut self, target: u64, new_id: u64, side: Side) -> bool {
        match self {
            Self::Pane(id) if *id == target => {
                let (a, b) = if side.first() { (new_id, target) } else { (target, new_id) };
                *self = Self::pair(side.axis(), Self::Pane(a), Self::Pane(b));
                true
            }
            Self::Pane(_) => false,
            Self::Split { a, b, .. } => a.insert(target, new_id, side) || b.insert(target, new_id, side),
        }
    }

    pub fn remove(self, target: u64) -> Option<Self> {
        match self {
            Self::Pane(id) => (id != target).then_some(Self::Pane(id)),
            Self::Split { axis, ratio, a, b } => match (a.remove(target), b.remove(target)) {
                (Some(a), Some(b)) => Some(Self::Split { axis, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(pane), None) | (None, Some(pane)) => Some(pane),
                (None, None) => None,
            },
        }
    }

    pub fn rename(&mut self, change: &impl Fn(u64) -> u64) {
        match self {
            Self::Pane(id) => *id = change(*id),
            Self::Split { a, b, .. } => { a.rename(change); b.rename(change); }
        }
    }

    pub fn contains(&self, target: u64) -> bool {
        match self {
            Self::Pane(id) => *id == target,
            Self::Split { a, b, .. } => a.contains(target) || b.contains(target),
        }
    }

    pub fn count(&self) -> u16 {
        match self {
            Self::Pane(_) => 1,
            Self::Split { a, b, .. } => a.count() + b.count(),
        }
    }

    /// Move a pane that is already in the tree. An impossible move changes nothing.
    pub fn relocate(self, id: u64, drop: Drop) -> Self {
        let possible = self.contains(id) && self.count() > 1 && match drop {
            Drop::Edge(_) => true,
            Drop::Beside(target, _) | Drop::Swap(target) => target != id && self.contains(target),
        };
        if !possible { return self; }
        if let Drop::Swap(other) = drop {
            let mut layout = self;
            layout.rename(&|pane| if pane == id { other } else if pane == other { id } else { pane });
            return layout;
        }
        let mut rest = self.remove(id).expect("another pane remains");
        match drop {
            Drop::Beside(target, side) => { rest.insert(target, id, side); rest }
            Drop::Edge(side) if side.first() => Self::pair(side.axis(), Self::Pane(id), rest),
            Drop::Edge(side) => Self::pair(side.axis(), rest, Self::Pane(id)),
            Drop::Swap(_) => unreachable!(),
        }
    }

    fn min_size(&self, along: SplitAxis) -> f32 {
        match self {
            Self::Pane(_) => if along == SplitAxis::Right { MIN_PANE.x } else { MIN_PANE.y },
            Self::Split { axis, a, b, .. } => {
                let (a, b) = (a.min_size(along), b.min_size(along));
                if *axis == along { a + b + GAP } else { a.max(b) }
            }
        }
    }

    /// Rectangles for every pane and every border between them.
    pub fn place(&self, rect: Rect) -> (Vec<(u64, Rect)>, Vec<Divider>) {
        let (mut panes, mut dividers) = (Vec::new(), Vec::new());
        self.place_into(rect, &mut Vec::new(), &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn place_into(&self, rect: Rect, path: &mut Vec<bool>, panes: &mut Vec<(u64, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Self::Pane(id) => panes.push((*id, rect)),
            Self::Split { axis, ratio, a, b } => {
                let span = if *axis == SplitAxis::Right { rect.width() } else { rect.height() };
                let room = (span - GAP).max(0.0);
                let min = (a.min_size(*axis), b.min_size(*axis));
                let first = fit(room * ratio, room, min).round();
                let (one, border, two) = match axis {
                    SplitAxis::Right => {
                        let x = rect.min.x + first;
                        (Rect::from_min_max(rect.min, egui::pos2(x, rect.max.y)),
                         Rect::from_min_max(egui::pos2(x, rect.min.y), egui::pos2(x + GAP, rect.max.y)),
                         Rect::from_min_max(egui::pos2((x + GAP).min(rect.max.x), rect.min.y), rect.max))
                    }
                    SplitAxis::Down => {
                        let y = rect.min.y + first;
                        (Rect::from_min_max(rect.min, egui::pos2(rect.max.x, y)),
                         Rect::from_min_max(egui::pos2(rect.min.x, y), egui::pos2(rect.max.x, y + GAP)),
                         Rect::from_min_max(egui::pos2(rect.min.x, (y + GAP).min(rect.max.y)), rect.max))
                    }
                };
                dividers.push(Divider { path: path.clone(), axis: *axis, rect: border, area: rect, min });
                path.push(false);
                a.place_into(one, path, panes, dividers);
                *path.last_mut().unwrap() = true;
                b.place_into(two, path, panes, dividers);
                path.pop();
            }
        }
    }

    pub fn set_ratio(&mut self, divider: &Divider, value: f32) {
        let mut node = self;
        for &second in &divider.path {
            let Self::Split { a, b, .. } = node else { return; };
            node = if second { b } else { a };
        }
        if let Self::Split { ratio, .. } = node { *ratio = value; }
    }
}

/// Where the pane would go if it were released at `pos`, and the area to highlight.
pub(crate) fn drop_target(all: Rect, panes: &[(u64, Rect)], moving: u64, pos: Pos2) -> Option<(Drop, Rect)> {
    if !all.contains(pos) { return None; }
    if panes.len() > 2 {
        let (side, distance) = [
            (Side::Left, pos.x - all.min.x), (Side::Right, all.max.x - pos.x),
            (Side::Top, pos.y - all.min.y), (Side::Bottom, all.max.y - pos.y),
        ].into_iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        if distance < OUTER_EDGE { return Some((Drop::Edge(side), side.half(all))); }
    }
    let &(id, rect) = panes.iter().find(|(_, rect)| rect.contains(pos))?;
    if id == moving { return None; }
    let (side, distance) = Side::nearest(rect, pos);
    Some(if distance > 0.3 { (Drop::Swap(id), rect) } else { (Drop::Beside(id, side), side.half(rect)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three() -> PaneLayout {
        let mut layout = PaneLayout::Pane(0);
        assert!(layout.split(0, 1, SplitAxis::Right));
        assert!(layout.split(1, 2, SplitAxis::Down));
        layout
    }

    fn area() -> Rect { Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(1006.0, 606.0)) }

    fn rect_of(layout: &PaneLayout, id: u64) -> Rect {
        layout.place(area()).0.into_iter().find(|(pane, _)| *pane == id).unwrap().1
    }

    #[test]
    fn closing_a_pane_collapses_the_tree() {
        let mut layout = three();
        assert!(!layout.split(9, 3, SplitAxis::Right));
        assert_eq!(layout.count(), 3);
        let layout = layout.remove(1).unwrap();
        assert_eq!(layout.count(), 2);
        assert!(rect_of(&layout, 2).left() > rect_of(&layout, 0).right());
        assert!(PaneLayout::Pane(0).remove(0).is_none());
    }

    #[test]
    fn a_border_follows_the_mouse_and_stops_before_a_pane_disappears() {
        let mut layout = three();
        let border = |layout: &PaneLayout| layout.place(area()).1.remove(0);
        assert_eq!(rect_of(&layout, 0).width(), 500.0);
        let grabbed = border(&layout);
        layout.set_ratio(&grabbed, grabbed.ratio_at(egui::pos2(10.0 + 300.0 + GAP / 2.0, 200.0)));
        assert_eq!(rect_of(&layout, 0).width(), 300.0);
        assert_eq!(rect_of(&layout, 1).width(), 700.0);
        layout.set_ratio(&grabbed, grabbed.ratio_at(egui::pos2(-500.0, 200.0)));
        assert_eq!(rect_of(&layout, 0).width(), MIN_PANE.x);
        layout.set_ratio(&grabbed, grabbed.ratio_at(egui::pos2(5000.0, 200.0)));
        assert_eq!(rect_of(&layout, 1).width(), MIN_PANE.x);

        let inner = layout.place(area()).1.remove(1);
        assert_eq!(inner.axis, SplitAxis::Down);
        layout.set_ratio(&inner, inner.ratio_at(egui::pos2(900.0, 20.0 + 400.0 + GAP / 2.0)));
        assert_eq!(rect_of(&layout, 1).height(), 400.0);
        assert_eq!(rect_of(&layout, 2).height(), 200.0);
    }

    #[test]
    fn panes_never_overlap_even_in_a_tiny_window() {
        let layout = three();
        for size in [egui::vec2(1006.0, 606.0), egui::vec2(120.0, 60.0), egui::vec2(3.0, 3.0)] {
            let all = Rect::from_min_size(egui::pos2(0.0, 0.0), size);
            let (panes, _) = layout.place(all);
            assert_eq!(panes.len(), 3);
            for (i, (_, a)) in panes.iter().enumerate() {
                assert!(a.width() >= 0.0 && a.height() >= 0.0, "{a:?}");
                for (_, b) in &panes[i + 1..] {
                    let common = a.intersect(*b);
                    assert!(common.width() <= 0.0 || common.height() <= 0.0, "{a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn the_drop_place_depends_on_where_the_pane_is_released() {
        let layout = three();
        let (panes, _) = layout.place(area());
        let left = rect_of(&layout, 0);
        let target = |pos| drop_target(area(), &panes, 2, pos).map(|(drop, _)| drop);
        assert_eq!(target(left.center()), Some(Drop::Swap(0)));
        assert_eq!(target(egui::pos2(left.left() + 60.0, left.center().y)), Some(Drop::Beside(0, Side::Left)));
        assert_eq!(target(egui::pos2(left.center().x, left.bottom() - 60.0)), Some(Drop::Beside(0, Side::Bottom)));
        assert_eq!(target(egui::pos2(left.left() + 5.0, left.center().y)), Some(Drop::Edge(Side::Left)));
        assert_eq!(target(rect_of(&layout, 2).center()), None, "onto itself");
        assert_eq!(target(egui::pos2(0.0, 0.0)), None, "outside the tab");
    }

    #[test]
    fn moving_a_pane_keeps_all_of_them() {
        let swapped = three().relocate(0, Drop::Swap(2));
        assert!(rect_of(&swapped, 2).height() > rect_of(&swapped, 0).height());

        let beside = three().relocate(2, Drop::Beside(0, Side::Top));
        assert_eq!(beside.count(), 3);
        assert!(rect_of(&beside, 2).bottom() < rect_of(&beside, 0).top());
        assert_eq!(rect_of(&beside, 1).height(), area().height());

        let edge = three().relocate(2, Drop::Edge(Side::Bottom));
        assert_eq!(edge.count(), 3);
        assert_eq!(rect_of(&edge, 2).width(), area().width());

        for impossible in [Drop::Swap(9), Drop::Beside(0, Side::Left), Drop::Beside(9, Side::Left)] {
            assert_eq!(rect_of(&three().relocate(0, impossible), 0), rect_of(&three(), 0));
        }
        assert_eq!(PaneLayout::Pane(0).relocate(0, Drop::Edge(Side::Left)).count(), 1);
    }
}
