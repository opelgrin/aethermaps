//! Lines cut at the edges of a regional map.

/// A point (`m` east and north of the centre) on a map.
pub(super) type PointM = (f64, f64);

/// Parts of a polyline inside `[±half.0, ±half.1]`, cut exactly at the edges.
pub(super) fn clip_runs(points: &[PointM], half: PointM) -> Vec<Vec<PointM>> {
    let mut runs: Vec<Vec<PointM>> = Vec::new();
    let mut open = false;
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let Some((t0, t1)) = clip_segment(a, b, half) else {
            open = false;
            continue;
        };
        let at = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        if !open || t0 > 0.0 {
            runs.push(vec![if t0 > 0.0 { at(t0) } else { a }]);
        }
        if let Some(run) = runs.last_mut() {
            run.push(if t1 < 1.0 { at(t1) } else { b });
        }
        open = t1 >= 1.0;
    }
    runs
}

/// Shares of the segment from `a` to `b` at which it enters and leaves `[±half.0, ±half.1]`.
fn clip_segment(a: PointM, b: PointM, half: PointM) -> Option<(f64, f64)> {
    let (mut enters, mut leaves) = (0.0_f64, 1.0_f64);
    for (from, to, limit) in [(a.0, b.0, half.0), (a.1, b.1, half.1)] {
        let step = to - from;
        if step == 0.0 {
            if from.abs() > limit {
                return None;
            }
            continue;
        }
        let (t, u) = ((-limit - from) / step, (limit - from) / step);
        enters = enters.max(t.min(u));
        leaves = leaves.min(t.max(u));
    }
    (enters < leaves).then_some((enters, leaves))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_at_the_edges_it_crosses() {
        let half = (10.0, 5.0);
        // In from the west, out to the north, and back in through the north edge from outside.
        // Using y: 20 -> 0 makes the north-edge crossing t = 0.75 exact in binary floating point.
        let line = [
            (-20.0, 0.0),
            (0.0, 0.0),
            (0.0, 20.0),
            (4.0, 20.0),
            (4.0, 0.0),
        ];
        let runs = clip_runs(&line, half);
        assert_eq!(
            runs,
            vec![
                vec![(-10.0, 0.0), (0.0, 0.0), (0.0, 5.0)],
                vec![(4.0, 5.0), (4.0, 0.0)],
            ]
        );

        let corner = clip_runs(&[(0.0, 9.0), (14.0, -5.0)], half);
        assert_eq!(corner, vec![vec![(4.0, 5.0), (10.0, -1.0)]]);
        assert_eq!(clip_runs(&[(0.0, 9.0), (3.0, 7.0)], half).len(), 0);
    }
}
