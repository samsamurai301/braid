//! The ordered strip treemap (Bederson, Shneiderman and Wattenberg,
//! "Ordered and quantum treemaps", 2002): items keep their order, left to
//! right in rows from top to bottom, and a row grows while that improves
//! its average aspect ratio.

use crate::Rect;

/// Lays out `(index, weight)` items in order inside `rect`, writing each
/// item's rectangle to `out[index]`.
pub(crate) fn layout(items: &[(usize, f64)], rect: Rect, out: &mut [Rect]) {
    let total: f64 = items.iter().map(|(_, w)| w.max(0.0)).sum();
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
    let mut y = rect.y;
    let mut start = 0;
    while start < items.len() {
        let mut end = start + 1;
        let mut sum = items[start].1.max(0.0);
        let mut best = mean_aspect(&items[start..end], sum, rect.w, scale);
        while end < items.len() {
            let grown = sum + items[end].1.max(0.0);
            let aspect = mean_aspect(&items[start..=end], grown, rect.w, scale);
            if aspect > best {
                break;
            }
            best = aspect;
            sum = grown;
            end += 1;
        }
        let row_h = if end == items.len() {
            // The last row takes what's left, so rounding never leaves a gap.
            rect.y + rect.h - y
        } else {
            sum * scale / rect.w
        };
        let mut x = rect.x;
        for (k, (i, w)) in items[start..end].iter().enumerate() {
            let iw = if k + 1 == end - start {
                rect.x + rect.w - x
            } else if sum > 0.0 {
                w.max(0.0) / sum * rect.w
            } else {
                0.0
            };
            out[*i] = Rect {
                x,
                y,
                w: iw,
                h: row_h,
            };
            x += iw;
        }
        y += row_h;
        start = end;
    }
}

fn mean_aspect(items: &[(usize, f64)], sum: f64, width: f64, scale: f64) -> f64 {
    if sum <= 0.0 {
        return f64::INFINITY;
    }
    let h = sum * scale / width;
    let total: f64 = items
        .iter()
        .map(|(_, w)| {
            let iw = w.max(0.0) / sum * width;
            if iw <= 0.0 || h <= 0.0 {
                f64::INFINITY
            } else {
                (iw / h).max(h / iw)
            }
        })
        .sum();
    total / items.len() as f64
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
