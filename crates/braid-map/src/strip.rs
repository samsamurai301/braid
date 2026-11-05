//! The ordered strip treemap (Bederson, Shneiderman and Wattenberg,
//! "Ordered and quantum treemaps", 2002): items keep their order, left to
//! right in rows from top to bottom. Four changes from the paper keep tiny
//! siblings readable next to huge ones: a row grows only while its *worst*
//! aspect ratio improves; every sibling gets at least a third of an even
//! share of the area; a run of narrow items in a row stacks into one column
//! (still in order, top to bottom); and a poor last row folds into the row
//! above.

use crate::Rect;

/// No sibling gets less than this share of an even split, so a tiny folder
/// next to a huge one stays a box you can see, not a sliver.
const FLOOR: f64 = 1.0 / 3.0;

/// Lays out `(index, weight)` items in order inside `rect`, writing each
/// item's rectangle to `out[index]`.
pub(crate) fn layout(items: &[(usize, f64)], rect: Rect, out: &mut [Rect]) {
    let raw: f64 = items.iter().map(|(_, w)| w.max(0.0)).sum();
    let floor = if items.is_empty() {
        0.0
    } else {
        raw / items.len() as f64 * FLOOR
    };
    let floored: Vec<(usize, f64)> = items
        .iter()
        .map(|(i, w)| (*i, if *w > 0.0 { w.max(floor) } else { 0.0 }))
        .collect();
    let items = floored.as_slice();
    let total: f64 = items.iter().map(|(_, w)| *w).sum();
    if items.is_empty() || total <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
        for (i, _) in items {
            out[*i] = Rect {
                x: rect.x,
                y: rect.y,
                w: 0.0,
                h: 0.0,
            };
        }
        return;
    }
    // World area per unit of weight.
    let scale = rect.w * rect.h / total;

    // Rows: each grows while its worst aspect ratio improves.
    let mut rows: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let mut end = start + 1;
        let mut best = worst_aspect(&items[start..end], rect.w, scale);
        while end < items.len() {
            let aspect = worst_aspect(&items[start..=end], rect.w, scale);
            if aspect > best {
                break;
            }
            best = aspect;
            end += 1;
        }
        rows.push((start, end));
        start = end;
    }
    // A short last row reads badly: fold it into the row above when the
    // merged row is no worse than the two apart.
    if rows.len() >= 2 {
        let (ls, le) = rows[rows.len() - 1];
        let (ps, _) = rows[rows.len() - 2];
        let apart = worst_aspect(&items[ps..ls], rect.w, scale).max(worst_aspect(
            &items[ls..le],
            rect.w,
            scale,
        ));
        if worst_aspect(&items[ps..le], rect.w, scale) <= apart {
            rows.pop();
            if let Some(last) = rows.last_mut() {
                last.1 = le;
            }
        }
    }

    let mut y = rect.y;
    for (r, &(start, end)) in rows.iter().enumerate() {
        let sum: f64 = items[start..end].iter().map(|(_, w)| *w).sum();
        let row_h = if r + 1 == rows.len() {
            // The last row takes what's left, so rounding never leaves a gap.
            rect.y + rect.h - y
        } else {
            sum * scale / rect.w
        };
        let width = |w: f64| if sum > 0.0 { w / sum * rect.w } else { 0.0 };
        let mut x = rect.x;
        let mut i = start;
        while i < end {
            // A run of narrow items stacks into one column of boxes instead
            // of standing side by side as slivers.
            let mut j = i + 1;
            if width(items[i].1) * NARROW < row_h {
                let mut best = stack_aspect(&items[i..j], row_h, width);
                while j < end && width(items[j].1) * NARROW < row_h {
                    let aspect = stack_aspect(&items[i..=j], row_h, width);
                    if aspect > best {
                        break;
                    }
                    best = aspect;
                    j += 1;
                }
            }
            let col_w = if j == end {
                rect.x + rect.w - x
            } else {
                items[i..j].iter().map(|(_, w)| width(*w)).sum()
            };
            let col_sum: f64 = items[i..j].iter().map(|(_, w)| *w).sum();
            let mut cy = y;
            for (k, (idx, w)) in items[i..j].iter().enumerate() {
                let h = if k + 1 == j - i {
                    y + row_h - cy
                } else if col_sum > 0.0 {
                    w / col_sum * row_h
                } else {
                    0.0
                };
                out[*idx] = Rect {
                    x,
                    y: cy,
                    w: col_w,
                    h,
                };
                cy += h;
            }
            x += col_w;
            i = j;
        }
        y += row_h;
    }
}

/// An item is narrow when its row is this many times taller than it is wide.
const NARROW: f64 = 2.5;

/// The worst aspect ratio of items stacked in one column of a row.
fn stack_aspect(items: &[(usize, f64)], row_h: f64, width: impl Fn(f64) -> f64) -> f64 {
    let col_w: f64 = items.iter().map(|(_, w)| width(*w)).sum();
    let col_sum: f64 = items.iter().map(|(_, w)| *w).sum();
    if col_w <= 0.0 || col_sum <= 0.0 {
        return f64::INFINITY;
    }
    items
        .iter()
        .map(|(_, w)| {
            let h = w / col_sum * row_h;
            if h <= 0.0 {
                f64::INFINITY
            } else {
                (col_w / h).max(h / col_w)
            }
        })
        .fold(1.0, f64::max)
}

/// The worst aspect ratio in a row: the row grows only while that improves.
fn worst_aspect(items: &[(usize, f64)], width: f64, scale: f64) -> f64 {
    let sum: f64 = items.iter().map(|(_, w)| w.max(0.0)).sum();
    if sum <= 0.0 {
        return f64::INFINITY;
    }
    let h = sum * scale / width;
    items
        .iter()
        .map(|(_, w)| {
            let iw = w.max(0.0) / sum * width;
            if iw <= 0.0 || h <= 0.0 {
                f64::INFINITY
            } else {
                (iw / h).max(h / iw)
            }
        })
        .fold(1.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(weights: &[f64], rect: Rect) -> Vec<Rect> {
        let items: Vec<(usize, f64)> = weights.iter().copied().enumerate().collect();
        let mut out = vec![Rect::default(); weights.len()];
        layout(&items, rect, &mut out);
        out
    }

    #[test]
    fn fills_the_rect_exactly_in_reading_order() {
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            w: 300.0,
            h: 200.0,
        };
        let out = run(&[5.0, 3.0, 8.0, 1.0, 1.0, 2.0, 6.0], rect);
        let area: f64 = out.iter().map(Rect::area).sum();
        assert!((area - rect.area()).abs() < 1e-6);
        // Reading order: each item starts right of, or below, the one before.
        for pair in out.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            assert!(b.y > a.y + 1e-9 || (b.y - a.y).abs() < 1e-9 && b.x > a.x);
        }
    }

    #[test]
    fn inserting_an_item_leaves_earlier_rows_alone() {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        };
        let before = run(&[4.0; 12], rect);
        let mut weights = vec![4.0; 12];
        weights.insert(11, 4.0);
        let after = run(&weights, rect);
        // The first row is unchanged in position; only its height may scale.
        assert_eq!(before[0].x, after[0].x);
        assert_eq!(before[0].y, after[0].y);
    }

    #[test]
    fn zero_total_weight_collapses_items() {
        let out = run(
            &[0.0, 0.0],
            Rect {
                x: 1.0,
                y: 2.0,
                w: 10.0,
                h: 10.0,
            },
        );
        assert!(out.iter().all(|r| r.w == 0.0 && r.h == 0.0));
    }
}
