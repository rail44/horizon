//! Geometric direction resolution for workspace mode (`docs/recursive-
//! layout-design.md`'s slice 4, Focus navigation decision): `hjkl` resolves
//! to the *nearest pane in that direction by rectangle geometry* (bspwm
//! style), not by walking the layout tree's structure (i3's tree-structural
//! resolution is the source of its well-known "focus direction depends on
//! split history" wart). Both halves here are pure functions of the tree,
//! testable without a window; `workspace::mode::move_cursor` and
//! `workspace::reorder::swap_cursor` are the callers.

use super::mode::{Cursor, Direction};
use super::types::{LayoutNode, SplitAxis};

/// How much of a tab group's height its strip takes, in the relative unit
/// space: only where it is relative to its neighbours matters.
const STRIP: f32 = 0.05;

/// A pane's rectangle in *relative unit space*: the root viewport is always
/// `(0, 0)`..`(1, 1)` regardless of the window's actual pixel size. Nearest-
/// neighbor resolution only cares about relative position and overlap along
/// each axis, which is scale-invariant, so there is no need to thread real
/// pixel geometry through this layer. `x`/`y` are the top-left corner,
/// `w`/`h` the extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    const UNIT: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn center_x(&self) -> f32 {
        self.x + self.w / 2.0
    }

    fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// Every pane's rectangle in `node`, recursively subdividing `Rect::UNIT`
/// by each `Split`'s axis and child weights (`Horizontal` divides width,
/// `Vertical` divides height). Order matches
/// `LayoutNode::pane_ids`'s pre-order, which `nearest_in_direction` relies
/// on as its final, deterministic tie-break.
#[cfg(test)]
pub fn pane_rects(node: &LayoutNode) -> Vec<(super::types::PaneId, Rect)> {
    (layout_rects(node).into_iter())
        .filter_map(|(cursor, rect)| match cursor {
            Cursor::Pane(pane_id) => Some((pane_id, rect)),
            Cursor::Strip(_) => None,
        })
        .collect()
}

/// Every place the workspace-mode cursor can rest on screen, with its
/// rectangle: each visible pane, and each visible tab group's strip, a
/// band along the top of the group above its shown tab.
pub fn layout_rects(node: &LayoutNode) -> Vec<(Cursor, Rect)> {
    let mut out = Vec::new();
    collect_rects(node, Rect::UNIT, &mut out);
    out
}

fn collect_rects(node: &LayoutNode, rect: Rect, out: &mut Vec<(Cursor, Rect)>) {
    match node {
        LayoutNode::Pane(pane_id) => out.push((Cursor::Pane(*pane_id), rect)),
        LayoutNode::Tabs(group) => {
            let strip = rect.h * STRIP;
            out.push((Cursor::Strip(group.id), Rect { h: strip, ..rect }));
            if let Some(tab) = group.shown_tab() {
                let content = Rect {
                    y: rect.y + strip,
                    h: rect.h - strip,
                    ..rect
                };
                collect_rects(&tab.root, content, out);
            }
        }
        LayoutNode::Split { axis, children } => {
            let total_weight: f32 = children.iter().map(|child| child.weight).sum();
            let mut offset = 0.0;
            for child in children {
                let share = if total_weight > 0.0 {
                    child.weight / total_weight
                } else {
                    1.0 / children.len() as f32
                };
                let child_rect = match axis {
                    SplitAxis::Horizontal => Rect {
                        x: rect.x + offset * rect.w,
                        y: rect.y,
                        w: share * rect.w,
                        h: rect.h,
                    },
                    SplitAxis::Vertical => Rect {
                        x: rect.x,
                        y: rect.y + offset * rect.h,
                        w: rect.w,
                        h: share * rect.h,
                    },
                };
                collect_rects(&child.node, child_rect, out);
                offset += share;
            }
        }
    }
}

/// Resolves a directional move from `current` to the nearest pane in
/// `rects`. A pane qualifies when it lies in `direction` from `current`
/// (its leading edge at or past `current`'s trailing edge on the move axis)
/// and shares any extent with `current` on the perpendicular axis. Among
/// qualifying panes, picks by, in order: the smallest gap on the move axis;
/// the largest perpendicular overlap; the smallest perpendicular
/// center-to-center distance; and finally pre-order position in `rects` --
/// a deterministic tie-break for the fully symmetric cases (see this
/// module's tests). Returns `None` when nothing qualifies (`current` is at
/// that edge) or `current` itself isn't in `rects`.
pub fn nearest_in_direction<K: Copy + Eq>(
    rects: &[(K, Rect)],
    current: K,
    direction: Direction,
) -> Option<K> {
    const EPS: f32 = 1e-4;

    let current_rect = rects.iter().find(|(id, _)| *id == current)?.1;

    rects
        .iter()
        .enumerate()
        .filter(|(_, (id, _))| *id != current)
        .filter_map(|(index, (id, rect))| {
            let gap = match direction {
                Direction::Right => rect.x - current_rect.right(),
                Direction::Left => current_rect.x - rect.right(),
                Direction::Down => rect.y - current_rect.bottom(),
                Direction::Up => current_rect.y - rect.bottom(),
            };
            if gap < -EPS {
                return None;
            }

            let (overlap, center_diff) = match direction {
                Direction::Left | Direction::Right => (
                    overlap_span(rect.y, rect.bottom(), current_rect.y, current_rect.bottom()),
                    (rect.center_y() - current_rect.center_y()).abs(),
                ),
                Direction::Up | Direction::Down => (
                    overlap_span(rect.x, rect.right(), current_rect.x, current_rect.right()),
                    (rect.center_x() - current_rect.center_x()).abs(),
                ),
            };
            if overlap <= EPS {
                return None;
            }

            Some((gap.max(0.0), -overlap, center_diff, index, *id))
        })
        .min_by(|a, b| {
            (a.0, a.1, a.2, a.3)
                .partial_cmp(&(b.0, b.1, b.2, b.3))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|candidate| candidate.4)
}

fn overlap_span(a_start: f32, a_end: f32, b_start: f32, b_end: f32) -> f32 {
    (a_end.min(b_end) - a_start.max(b_start)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{LayoutChild, NodeKey, PaneId};
    use ephyra::gens;

    const EPS: f32 = 1e-3;

    /// A tree of panes made as the workspace makes one: each split
    /// `(target, vertical, before)` puts a new pane beside the `target`-th
    /// pane (counted round), then the splits' children take `weights` in
    /// turn.
    fn tree(splits: &[(u8, bool, bool)], weights: &[u8]) -> LayoutNode {
        let mut root = LayoutNode::Pane(PaneId::new());
        for &(target, vertical, before) in splits {
            let panes = root.pane_ids();
            let target = panes[usize::from(target) % panes.len()];
            let axis = match vertical {
                true => SplitAxis::Vertical,
                false => SplitAxis::Horizontal,
            };
            let new = LayoutNode::Pane(PaneId::new());
            root.split_beside(NodeKey::Pane(target), new, axis, before);
            root.flatten();
        }
        let mut weights = weights.iter().map(|weight| f32::from(*weight));
        weigh(&mut root, &mut weights);
        root
    }

    fn weigh(node: &mut LayoutNode, weights: &mut dyn Iterator<Item = f32>) {
        if let LayoutNode::Split { children, .. } = node {
            for child in children {
                child.weight = weights.next().unwrap_or(1.0);
                weigh(&mut child.node, weights);
            }
        }
    }

    /// The splits and weights a tree is made of.
    fn trees() -> impl ephyra::Gen<Value = (Vec<(u8, bool, bool)>, Vec<u8>)> {
        let split = (
            gens::int(0u8..=15),
            gens::pick_from(vec![false, true]),
            gens::pick_from(vec![false, true]),
        );
        (
            gens::vec(split).len(0..=8),
            gens::vec(gens::int(1u8..=9)).len(0..=16),
        )
    }

    /// The panes' rectangles fill the viewport, none over another, in the
    /// tree's order.
    #[ephyra::test(gen = trees(), tests = 2_000)]
    fn the_panes_tile_the_viewport_in_the_trees_order(
        input: (Vec<(u8, bool, bool)>, Vec<u8>),
    ) -> Result<(), String> {
        let root = tree(&input.0, &input.1);
        let rects = pane_rects(&root);
        let ids: Vec<PaneId> = rects.iter().map(|(id, _)| *id).collect();
        if ids != root.pane_ids() {
            return Err(format!("out of the tree's order: {root:?}"));
        }
        let area: f32 = rects.iter().map(|(_, rect)| rect.w * rect.h).sum();
        if (area - 1.0).abs() > EPS {
            return Err(format!("covers {area} of the viewport: {rects:?}"));
        }
        for (index, (_, a)) in rects.iter().enumerate() {
            let inside =
                a.x >= -EPS && a.y >= -EPS && a.right() <= 1.0 + EPS && a.bottom() <= 1.0 + EPS;
            if !inside || a.w <= 0.0 || a.h <= 0.0 {
                return Err(format!("{a:?} is not in the viewport"));
            }
            for (_, b) in &rects[index + 1..] {
                let across = overlap_span(a.x, a.right(), b.x, b.right());
                let down = overlap_span(a.y, a.bottom(), b.y, b.bottom());
                if across * down > EPS * EPS {
                    return Err(format!("{a:?} and {b:?} overlap"));
                }
            }
        }
        Ok(())
    }

    /// A move goes nowhere exactly from a pane at that edge of the
    /// viewport; anywhere else it goes to a pane touching this one on
    /// that side, beside it across.
    #[ephyra::test(gen = trees(), tests = 2_000)]
    fn a_move_goes_to_a_pane_touching_that_side_or_nowhere_at_the_edge(
        input: (Vec<(u8, bool, bool)>, Vec<u8>),
    ) -> Result<(), String> {
        let root = tree(&input.0, &input.1);
        let rects = pane_rects(&root);
        let directions = [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ];
        for &(id, rect) in &rects {
            for direction in directions {
                let at_edge = match direction {
                    Direction::Left => rect.x <= EPS,
                    Direction::Right => rect.right() >= 1.0 - EPS,
                    Direction::Up => rect.y <= EPS,
                    Direction::Down => rect.bottom() >= 1.0 - EPS,
                };
                let to = nearest_in_direction(&rects, id, direction);
                let Some(to) = to else {
                    if at_edge {
                        continue;
                    }
                    return Err(format!("nowhere {direction:?} of {rect:?}: {rects:?}"));
                };
                if at_edge {
                    return Err(format!("{direction:?} past the edge from {rect:?}"));
                }
                let other = rect_of(&rects, to);
                let (gap, across) = match direction {
                    Direction::Right => (
                        other.x - rect.right(),
                        overlap_span(other.y, other.bottom(), rect.y, rect.bottom()),
                    ),
                    Direction::Left => (
                        rect.x - other.right(),
                        overlap_span(other.y, other.bottom(), rect.y, rect.bottom()),
                    ),
                    Direction::Down => (
                        other.y - rect.bottom(),
                        overlap_span(other.x, other.right(), rect.x, rect.right()),
                    ),
                    Direction::Up => (
                        rect.y - other.bottom(),
                        overlap_span(other.x, other.right(), rect.x, rect.right()),
                    ),
                };
                if gap.abs() > EPS || across <= 0.0 {
                    return Err(format!(
                        "{direction:?} of {rect:?} to {other:?}, not touching"
                    ));
                }
            }
        }
        Ok(())
    }

    fn rect_of(rects: &[(PaneId, Rect)], id: PaneId) -> Rect {
        rects
            .iter()
            .find(|(rect_id, _)| *rect_id == id)
            .expect("pane present in rects")
            .1
    }

    // --- `pane_rects` -----------------------------------------------------

    #[test]
    fn a_horizontal_split_divides_width_by_weight() {
        let a = PaneId::new();
        let b = PaneId::new();
        let root = LayoutNode::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
                LayoutChild {
                    node: LayoutNode::Pane(a),
                    weight: 3.0,
                },
                LayoutChild {
                    node: LayoutNode::Pane(b),
                    weight: 1.0,
                },
            ],
        };

        let rects = pane_rects(&root);

        assert_eq!(
            rect_of(&rects, a),
            Rect {
                x: 0.0,
                y: 0.0,
                w: 0.75,
                h: 1.0
            }
        );
        assert_eq!(
            rect_of(&rects, b),
            Rect {
                x: 0.75,
                y: 0.0,
                w: 0.25,
                h: 1.0
            }
        );
    }

    #[test]
    fn a_vertical_split_divides_height_by_weight() {
        let a = PaneId::new();
        let b = PaneId::new();
        let root = LayoutNode::Split {
            axis: SplitAxis::Vertical,
            children: vec![
                LayoutChild {
                    node: LayoutNode::Pane(a),
                    weight: 1.0,
                },
                LayoutChild {
                    node: LayoutNode::Pane(b),
                    weight: 1.0,
                },
            ],
        };

        let rects = pane_rects(&root);

        assert_eq!(
            rect_of(&rects, a),
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 0.5
            }
        );
        assert_eq!(
            rect_of(&rects, b),
            Rect {
                x: 0.0,
                y: 0.5,
                w: 1.0,
                h: 0.5
            }
        );
    }

    // --- `nearest_in_direction` --------------------------------------------

    /// A wide left pane spanning the full height, beside a right column
    /// split top/bottom -- an asymmetric layout where moving right from the
    /// left pane has two equally-overlapping, equally-centered candidates
    /// (`docs/recursive-layout-design.md`'s tie-break case). Pre-order is
    /// `[left, r_top, r_bottom]`.
    fn l_shape() -> (LayoutNode, PaneId, PaneId, PaneId) {
        let left = PaneId::new();
        let r_top = PaneId::new();
        let r_bottom = PaneId::new();
        let root = LayoutNode::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
                LayoutChild {
                    node: LayoutNode::Pane(left),
                    weight: 2.0,
                },
                LayoutChild {
                    node: LayoutNode::Split {
                        axis: SplitAxis::Vertical,
                        children: vec![
                            LayoutChild {
                                node: LayoutNode::Pane(r_top),
                                weight: 1.0,
                            },
                            LayoutChild {
                                node: LayoutNode::Pane(r_bottom),
                                weight: 1.0,
                            },
                        ],
                    },
                    weight: 1.0,
                },
            ],
        };
        (root, left, r_top, r_bottom)
    }

    #[test]
    fn a_tie_between_equally_near_panes_goes_to_the_first_in_pre_order() {
        let (root, left, r_top, _r_bottom) = l_shape();
        let rects = pane_rects(&root);

        // `left` overlaps both `r_top` and `r_bottom` equally (same gap,
        // same overlap fraction, same perpendicular-center distance) --
        // the tie must resolve deterministically to the pre-order-first
        // candidate, `r_top`.
        assert_eq!(
            nearest_in_direction(&rects, left, Direction::Right),
            Some(r_top)
        );
    }

    #[test]
    fn a_larger_perpendicular_overlap_wins_over_a_smaller_one_at_the_same_gap() {
        // Left column is one full-height pane; right column is split into a
        // large top pane and a small bottom sliver. Moving right from the
        // left pane must prefer the large-overlap top candidate over the
        // sliver, even though both are at the same gap (0).
        let left = PaneId::new();
        let r_top = PaneId::new();
        let r_bottom = PaneId::new();
        let root = LayoutNode::Split {
            axis: SplitAxis::Horizontal,
            children: vec![
                LayoutChild {
                    node: LayoutNode::Pane(left),
                    weight: 1.0,
                },
                LayoutChild {
                    node: LayoutNode::Split {
                        axis: SplitAxis::Vertical,
                        children: vec![
                            LayoutChild {
                                node: LayoutNode::Pane(r_top),
                                weight: 9.0,
                            },
                            LayoutChild {
                                node: LayoutNode::Pane(r_bottom),
                                weight: 1.0,
                            },
                        ],
                    },
                    weight: 1.0,
                },
            ],
        };
        let rects = pane_rects(&root);

        assert_eq!(
            nearest_in_direction(&rects, left, Direction::Right),
            Some(r_top)
        );
    }

    #[test]
    fn nearest_in_direction_is_none_for_a_pane_id_not_in_rects() {
        let (root, ..) = l_shape();
        let rects = pane_rects(&root);
        let unknown = PaneId::new();

        assert_eq!(
            nearest_in_direction(&rects, unknown, Direction::Right),
            None
        );
    }
}
