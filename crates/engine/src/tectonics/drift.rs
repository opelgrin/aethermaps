//! Moves the fragments of the assembled crust to their present positions.

use super::crust::{OutlineWarp, fragment_margin};
use super::layout::Craton;
use super::params::TectonicParams;
use super::random::Rng;
use super::sphere::{Rotation, Vec3, add_scaled, angle, cross, tangent_towards, unit};

/// Arc moved per drift step (`rad`).
const STEP_RAD: f64 = 0.015;
/// Gap over which neighbouring fragments stop pushing each other apart (`rad`).
const PUSH_RANGE_RAD: f64 = 0.45;

/// A fragment's pre-drift area, summarized as sample points.
#[derive(Debug, Clone)]
pub(super) struct FragmentShape {
    /// Points inside the fragment with their share of the sphere.
    pub(super) samples: Vec<(Vec3, f64)>,
    /// Area centroid.
    pub(super) center: Vec3,
    /// Share of the sphere covered.
    pub(super) area: f64,
}

impl FragmentShape {
    pub(super) fn new(samples: Vec<(Vec3, f64)>, fallback_center: Vec3) -> Self {
        let sum = samples
            .iter()
            .fold([0.0; 3], |acc, &(p, w)| add_scaled(acc, p, w));
        let area = samples.iter().map(|&(_, w)| w).sum();
        Self {
            center: if samples.is_empty() {
                fallback_center
            } else {
                unit(sum)
            },
            samples,
            area,
        }
    }

    /// Radius (`rad`) of a cap with the same area.
    fn radius_rad(&self) -> f64 {
        2.0 * self.area.clamp(0.0, 1.0).sqrt().asin()
    }
}

/// Present position of a fragment and the direction it last moved in.
#[derive(Debug, Clone, Copy)]
pub(super) struct MovedFragment {
    pub(super) rotation: Rotation,
    pub(super) center: Vec3,
    /// Axis (unit vector) about which the fragment is moving today.
    pub(super) axis: Vec3,
    /// Whether the fragment was driven back into a neighbour.
    pub(super) colliding: bool,
}

/// Drifts every fragment apart, then drives the requested number back together.
pub(super) fn drift_fragments(
    shapes: &[FragmentShape],
    cratons: &[Craton],
    rim: f64,
    warp: &OutlineWarp,
    params: &TectonicParams,
) -> Vec<MovedFragment> {
    let mut rng = Rng::new(params.layout_seed, 4);
    let mut moved = spread(shapes, params, &mut rng);
    let overlap = |moved: &[MovedFragment], mover: usize, target: usize| {
        overlap_fraction(&shapes[mover], moved, mover, target, |q| {
            fragment_margin(cratons, rim, target, warp.coarse(q)) > 0.0
        })
    };
    collide(&mut moved, shapes, params, &mut rng, overlap);
    moved
}

/// Pushes fragments apart along great circles, each at its own pace and with a slow spin.
fn spread(shapes: &[FragmentShape], params: &TectonicParams, rng: &mut Rng) -> Vec<MovedFragment> {
    let drift_rad = f64::from(params.drift_deg).to_radians();
    let continents = params.continent_count as usize;
    let mut moved: Vec<MovedFragment> = shapes
        .iter()
        .map(|s| MovedFragment {
            rotation: Rotation::IDENTITY,
            center: s.center,
            axis: rng.point(),
            colliding: false,
        })
        .collect();
    // Slivers lag behind the continents they were torn from.
    let pace: Vec<f64> = (0..shapes.len())
        .map(|i| {
            if i < continents {
                rng.range(0.6, 1.25)
            } else {
                rng.range(0.25, 0.8)
            }
        })
        .collect();
    let spin: Vec<f64> = shapes.iter().map(|_| rng.range(-0.45, 0.45)).collect();
    let radii: Vec<f64> = shapes.iter().map(FragmentShape::radius_rad).collect();

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "drift is bounded to 90 degrees, a few hundred steps at most"
    )]
    let steps = (drift_rad / STEP_RAD).round() as usize;
    for _ in 0..steps {
        let centers: Vec<Vec3> = moved.iter().map(|m| m.center).collect();
        for (i, m) in moved.iter_mut().enumerate() {
            let mut push = [0.0; 3];
            for (j, &other) in centers.iter().enumerate() {
                if i == j {
                    continue;
                }
                let gap = angle(m.center, other) - radii[i] - radii[j];
                let strength = radii[j] * (-gap.max(0.0) / PUSH_RANGE_RAD).exp();
                push = add_scaled(push, tangent_towards(m.center, other), -strength);
            }
            let strength = super::sphere::norm(push);
            if strength < 1.0e-6 {
                continue;
            }
            m.axis = unit(cross(m.center, push));
            let step = STEP_RAD * pace[i] * strength / (strength + 0.05);
            let turn =
                Rotation::about(m.axis, step).then(&Rotation::about(m.center, STEP_RAD * spin[i]));
            m.rotation = m.rotation.then(&turn);
            m.center = turn.apply(m.center);
        }
    }
    moved
}

/// Drives the closest free continents into a neighbour until their crust overlaps.
fn collide(
    moved: &mut [MovedFragment],
    shapes: &[FragmentShape],
    params: &TectonicParams,
    rng: &mut Rng,
    overlap: impl Fn(&[MovedFragment], usize, usize) -> f64,
) {
    const MAX_STEPS: usize = 260;
    let continents = params.continent_count as usize;
    for _ in 0..params.collision_count {
        let mut best = (f64::INFINITY, None);
        for i in (0..continents).filter(|&i| !moved[i].colliding) {
            for j in (0..continents).filter(|&j| shapes[j].area > shapes[i].area) {
                let gap = angle(moved[i].center, moved[j].center)
                    - shapes[i].radius_rad()
                    - shapes[j].radius_rad();
                if gap < best.0 {
                    best = (gap, Some((i, j)));
                }
            }
        }
        let Some((mover, target)) = best.1 else {
            return;
        };
        let goal = rng.range(0.05, 0.13);
        for _ in 0..MAX_STEPS {
            if overlap(moved, mover, target) >= goal {
                break;
            }
            let goal_center = moved[target].center;
            let m = &mut moved[mover];
            m.axis = unit(cross(m.center, goal_center));
            let turn = Rotation::about(m.axis, STEP_RAD);
            m.rotation = m.rotation.then(&turn);
            m.center = turn.apply(m.center);
        }
        moved[mover].colliding = true;
    }
}

/// Share of `mover`'s area lying on top of `target`.
fn overlap_fraction(
    shape: &FragmentShape,
    moved: &[MovedFragment],
    mover: usize,
    target: usize,
    inside_target: impl Fn(Vec3) -> bool,
) -> f64 {
    let covered: f64 = shape
        .samples
        .iter()
        .filter(|&&(q, _)| {
            let p = moved[mover].rotation.apply(q);
            inside_target(moved[target].rotation.apply_inverse(p))
        })
        .map(|&(_, w)| w)
        .sum();
    covered / shape.area.max(1.0e-9)
}
