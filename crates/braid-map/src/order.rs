//! Orders siblings so related ones sit side by side: by the Fiedler vector
//! of their relation graph (a one-dimensional embedding that keeps
//! connected nodes close), with input order as the tiebreak.

use std::collections::HashMap;

/// Returns the positions `0..n` in layout order. With no relations the
/// input order (alphabetical, from the caller) is kept.
pub(crate) fn fiedler_order(n: usize, edges: &HashMap<(usize, usize), f64>) -> Vec<usize> {
    let identity: Vec<usize> = (0..n).collect();
    if n <= 2 || edges.is_empty() {
        return identity;
    }
    let mut deg = vec![0.0f64; n];
    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for (&(a, b), &w) in edges {
        if a >= n || b >= n || a == b || w <= 0.0 {
            continue;
        }
        deg[a] += w;
        deg[b] += w;
        adj[a].push((b, w));
        adj[b].push((a, w));
    }
    let max_deg = deg.iter().copied().fold(0.0, f64::max);
    if max_deg <= 0.0 {
        return identity;
    }
    // Power iteration on (cI - L), kept orthogonal to the constant vector,
    // converges to the Fiedler vector. Starting from the input order makes
    // the result deterministic and keeps unrelated nodes in that order.
    let c = 2.0 * max_deg + 1.0;
    let mid = (n - 1) as f64 / 2.0;
    let mut v: Vec<f64> = (0..n).map(|i| i as f64 - mid).collect();
    normalize(&mut v);
    for _ in 0..500 {
        let mut w = vec![0.0; n];
        for i in 0..n {
            let mut s = (c - deg[i]) * v[i];
            for &(j, wt) in &adj[i] {
                s += wt * v[j];
            }
            w[i] = s;
        }
        let mean = w.iter().sum::<f64>() / n as f64;
        for x in &mut w {
            *x -= mean;
        }
        if !normalize(&mut w) {
            return identity;
        }
        v = w;
    }
    // Fix the sign so the first input node comes before the last one.
    if v[0] > v[n - 1] {
        for x in &mut v {
            *x = -*x;
        }
    }
    let mut order = identity;
    order.sort_by(|a, b| v[*a].total_cmp(&v[*b]).then(a.cmp(b)));
    order
}

fn normalize(v: &mut [f64]) -> bool {
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm <= 1e-12 || !norm.is_finite() {
        return false;
    }
    for x in v {
        *x /= norm;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_relations_keeps_input_order() {
        assert_eq!(fiedler_order(4, &HashMap::new()), vec![0, 1, 2, 3]);
    }

    #[test]
    fn puts_related_nodes_next_to_each_other() {
        // 0 relates to 3, 1 relates to 2; a chain 0-3, 3-1, 1-2.
        let edges: HashMap<(usize, usize), f64> = [((0, 3), 1.0), ((1, 3), 1.0), ((1, 2), 1.0)]
            .into_iter()
            .collect();
        let order = fiedler_order(4, &edges);
        let pos = |x: usize| order.iter().position(|&o| o == x).unwrap();
        assert_eq!((pos(0) as i64 - pos(3) as i64).abs(), 1);
        assert_eq!((pos(3) as i64 - pos(1) as i64).abs(), 1);
        assert_eq!((pos(1) as i64 - pos(2) as i64).abs(), 1);
        assert_eq!(order[0], 0);
    }
}
