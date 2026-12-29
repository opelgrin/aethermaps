//! A painted stroke: the ground within half its width of a line on the globe.

use super::sphere::{Vec3, add_scaled, angle, dot, norm, sub, tangent_towards, unit, walk};

/// Spacing of the points a stroke is reduced to, relative to its half-width. This also drops the
/// jitter of the hand that drew it.
const SPACING: f64 = 0.3;

/// A stroke in any one frame.
#[derive(Debug, Clone)]
pub(super) struct Stroke {
    /// Evenly spaced points of the line but for the last, which is its end.
    line: Vec<Vec3>,
    /// Half its width (`rad`).
    pub(super) radius_rad: f64,
}

/// A place on the line of a stroke.
#[derive(Debug, Clone, Copy)]
pub(super) struct Station {
    pub(super) point: Vec3,
    /// Unit tangent towards the end of the line; `None` if it is a single point.
    pub(super) ahead: Option<Vec3>,
}

impl Stroke {
    /// Stroke through `points`, which must not be empty.
    pub(super) fn new(points: &[Vec3], radius_rad: f64) -> Self {
        let step = SPACING * radius_rad;
        let mut line = vec![points[0]];
        let mut last = points[0];
        for &next in &points[1..] {
            // Lay down points until less than one step is left to the next corner.
            loop {
                let left = angle(last, next);
                if left < step {
                    break;
                }
                last = walk(last, tangent_towards(last, next), step);
                line.push(last);
            }
        }
        let end = points[points.len() - 1];
        // Shorter than that is a click by a shaky hand.
        if angle(last, end) > 0.5 * step {
            line.push(end);
        }
        Self { line, radius_rad }
    }

    pub(super) fn start(&self) -> Vec3 {
        self.line[0]
    }

    pub(super) fn points(&self) -> &[Vec3] {
        &self.line
    }

    /// Length of the line (`rad`).
    pub(super) fn length_rad(&self) -> f64 {
        self.line
            .windows(2)
            .map(|ends| angle(ends[0], ends[1]))
            .sum()
    }

    /// Place `along_rad` from the start of the line.
    pub(super) fn station(&self, along_rad: f64) -> Station {
        let mut left = along_rad;
        for ends in self.line.windows(2) {
            let length = angle(ends[0], ends[1]);
            if left <= length {
                let dir = tangent_towards(ends[0], ends[1]);
                let point = walk(ends[0], dir, left);
                // Carried along, so that it stays level at the point reached.
                let ahead = unit(add_scaled(ends[1], point, -dot(ends[1], point)));
                let is_at_end = angle(point, ends[1]) < 1.0e-9;
                return Station {
                    point,
                    ahead: Some(if is_at_end {
                        tangent_towards(point, ends[0]).map(|c| -c)
                    } else {
                        ahead
                    }),
                };
            }
            left -= length;
        }
        let end = self.line[self.line.len() - 1];
        Station {
            point: end,
            ahead: self
                .line
                .len()
                .checked_sub(2)
                .map(|i| tangent_towards(end, self.line[i]).map(|c| -c)),
        }
    }

    /// Distance (`rad`) from the line to `p`.
    pub(super) fn distance(&self, p: Vec3) -> f64 {
        self.nearest(p).0
    }

    /// Distance (`rad`) from the line to `p`, and how far along the line the nearest point lies.
    pub(super) fn nearest(&self, p: Vec3) -> (f64, f64) {
        let mut passed = 0.0;
        let mut best = (dot(p, self.line[0]), 0.0);
        for ends in self.line.windows(2) {
            // Pieces are short enough for their chords to stand for them.
            let along = sub(ends[1], ends[0]);
            let t = dot(sub(p, ends[0]), along) / dot(along, along).max(1.0e-12);
            let t = t.clamp(0.0, 1.0);
            let cos = dot(p, unit(add_scaled(ends[0], along, t)));
            let length = norm(along);
            if cos > best.0 {
                best = (cos, passed + t * length);
            }
            passed += length;
        }
        (best.0.clamp(-1.0, 1.0).acos(), best.1)
    }

    /// Whether the stroke covers `p`.
    #[cfg(test)]
    pub(super) fn covers(&self, p: Vec3) -> bool {
        self.distance(p) <= self.radius_rad
    }
}

#[cfg(test)]
mod tests {
    use super::super::sphere::from_lat_lon_deg;
    use super::*;

    #[test]
    fn strokes_keep_their_length_and_follow_their_corners() {
        let corners = [(0.0, 170.0), (0.0, -160.0), (25.0, -160.0)]
            .map(|(lat, lon)| from_lat_lon_deg(lat, lon));
        let stroke = Stroke::new(&corners, 0.1);
        assert!((stroke.length_rad().to_degrees() - 55.0).abs() < 1.0);
        for corner in corners {
            assert!(stroke.distance(corner) < 0.02);
        }
        assert!((stroke.distance(from_lat_lon_deg(-10.0, 180.0)).to_degrees() - 10.0).abs() < 0.1);
        let halfway = stroke.station(15.0_f64.to_radians());
        assert!(angle(halfway.point, from_lat_lon_deg(0.0, -175.0)) < 1.0e-6);
        let ahead = halfway.ahead.expect("a line has a direction");
        assert!(dot(ahead, tangent_towards(halfway.point, corners[1])) > 0.999);
    }

    #[test]
    fn a_click_is_a_round_stroke() {
        let p = from_lat_lon_deg(60.0, 20.0);
        for points in [&[p][..], &[p, from_lat_lon_deg(60.1, 20.0)]] {
            let stroke = Stroke::new(points, 0.2);
            assert_eq!(stroke.points(), [p]);
            assert!(stroke.station(0.3).ahead.is_none());
            assert!(stroke.covers(from_lat_lon_deg(71.0, 20.0)));
            assert!(!stroke.covers(from_lat_lon_deg(72.0, 20.0)));
        }
    }
}
