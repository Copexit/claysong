//! The one focus model: where Up, Down, Left and Right move the focus among a window's controls, ported from the old
//! renderer UI's `nav` and `nav_focus` so a controller walks a window as it walked an old one. A List is one control here: Up and Down move its selection item by item (virtualised items need not
//! exist), and leave it only past its first or last item.

/// A direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// Up.
    Up,
    /// Down.
    Down,
    /// Left.
    Left,
    /// Right.
    Right,
}

/// A control the focus can reach: where it is drawn (pixels: left, top, right, bottom) and whether any of it shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Item {
    /// Its box.
    pub rect: [f32; 4],
    /// The focus may go to it: some of it shows, or it is scrolled out of a view that the focus scrolls to it.
    pub shown: bool,
}

/// The nearest control from `cur` in `dir` among `rects`, by the edge distance along it and the overlap across it
/// (the old UI's `nav`): its index, or `None` when there is none that way. With no `cur`, the first.
#[must_use]
pub fn nav(rects: &[[f32; 4]], cur: Option<usize>, dir: Dir) -> Option<usize> {
    if rects.is_empty() {
        return None;
    }
    let Some(cur) = cur.filter(|c| *c < rects.len()) else { return Some(0) };
    let a = rects[cur];
    let (acx, acy) = ((a[0] + a[2]) * 0.5, (a[1] + a[3]) * 0.5);
    let mut best = None;
    let mut best_score = f32::INFINITY;
    for (i, b) in rects.iter().enumerate() {
        if i == cur {
            continue;
        }
        let (bcx, bcy) = ((b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5);
        let (along, across, off) = match dir {
            Dir::Up | Dir::Down => {
                let behind = if dir == Dir::Up { bcy >= acy - 0.5 } else { bcy <= acy + 0.5 };
                if behind {
                    continue;
                }
                let along = if dir == Dir::Up { a[1] - b[3] } else { b[1] - a[3] };
                (along, (a[0].max(b[0]) - a[2].min(b[2])).max(0.0), (bcx - acx).abs())
            }
            Dir::Left | Dir::Right => {
                let behind = if dir == Dir::Left { bcx >= acx - 0.5 } else { bcx <= acx + 0.5 };
                if behind {
                    continue;
                }
                let along = if dir == Dir::Left { a[0] - b[2] } else { b[0] - a[2] };
                (along, (a[1].max(b[1]) - a[3].min(b[3])).max(0.0), (bcy - acy).abs())
            }
        };
        let score = along.max(0.0) + 2.0 * across + 0.01 * off;
        if score < best_score {
            best_score = score;
            best = Some(i);
        }
    }
    best
}

/// Where `dir` moves the focus from `cur` among `items` (the old UI's `nav_focus`): among the controls that show, and
/// `cur`. The caller says which show: a control scrolled out of its view counts as shown (the focus scrolls it in),
/// one hidden otherwise does not.
#[must_use]
pub fn nav_focus(items: &[Item], cur: Option<usize>, dir: Dir) -> Option<usize> {
    let mut rects = Vec::with_capacity(items.len());
    let mut index = Vec::with_capacity(items.len());
    let mut at = None;
    for (i, it) in items.iter().enumerate() {
        if it.shown || Some(i) == cur {
            if Some(i) == cur {
                at = Some(rects.len());
            }
            rects.push(it.rect);
            index.push(i);
        }
    }
    nav(&rects, at, dir).and_then(|i| index.get(i).copied())
}

/// How far a view must scroll (its offset's change; 0 when it shows already) so the span `[top, top + h)` shows in
/// `[view_top, view_top + view_h)` (the old UI's `reveal_delta`): the nearest edge brought in, the span's top when it is
/// taller than the view.
#[must_use]
pub fn reveal_delta(top: f32, h: f32, view_top: f32, view_h: f32) -> f32 {
    if top < view_top {
        return top - view_top;
    }
    if top + h > view_top + view_h {
        let a = top - view_top;
        let b = top + h - view_top - view_h;
        return if a < b { a } else { b };
    }
    0.0
}

/// A List's selection moved by Up (`-1`) or Down (`1`): the item reached, or `None` past its ends (the focus leaves
/// the List then).
#[must_use]
pub fn list_step(selected: Option<u32>, count: u32, step: i32) -> Option<u32> {
    if count == 0 {
        return None;
    }
    let Some(s) = selected else { return Some(if step < 0 { count - 1 } else { 0 }) };
    let next = i64::from(s) + i64::from(step);
    u32::try_from(next).ok().filter(|n| *n < count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f32, y: f32) -> [f32; 4] {
        [x, y, x + 100.0, y + 40.0]
    }

    #[test]
    fn down_goes_to_the_next_row_and_right_to_the_next_column() {
        let rects = [r(0.0, 0.0), r(200.0, 0.0), r(0.0, 60.0), r(200.0, 60.0)];
        assert_eq!(nav(&rects, Some(0), Dir::Down), Some(2));
        assert_eq!(nav(&rects, Some(0), Dir::Right), Some(1));
        assert_eq!(nav(&rects, Some(3), Dir::Up), Some(1));
        assert_eq!(nav(&rects, Some(0), Dir::Up), None);
        assert_eq!(nav(&rects, None, Dir::Up), Some(0));
    }

    #[test]
    fn controls_scrolled_out_of_view_are_skipped() {
        let items = [
            Item { rect: r(0.0, 0.0), shown: true },
            Item { rect: r(0.0, 60.0), shown: false },
            Item { rect: r(0.0, 120.0), shown: true },
        ];
        assert_eq!(nav_focus(&items, Some(0), Dir::Down), Some(2));
    }

    #[test]
    fn a_lists_selection_walks_past_its_view_and_leaves_at_its_ends() {
        assert_eq!(list_step(Some(4), 10, 1), Some(5));
        assert_eq!(list_step(Some(9), 10, 1), None);
        assert_eq!(list_step(Some(0), 10, -1), None);
        assert_eq!(list_step(None, 10, -1), Some(9));
        assert_eq!(reveal_delta(500.0, 40.0, 0.0, 480.0), 60.0);
        assert_eq!(reveal_delta(-20.0, 40.0, 0.0, 480.0), -20.0);
        assert_eq!(reveal_delta(100.0, 40.0, 0.0, 480.0), 0.0);
    }
}
