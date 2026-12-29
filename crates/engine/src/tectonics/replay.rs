//! Replays a growing list of edits without starting over each time.

use std::sync::Arc;

use crate::error::EngineError;

use super::edit::{EditFrame, PlateEdit, rejected};
use super::layout::PlateLayout;
use super::{OPEN_OCEAN_LEVEL_KM, TectonicWorld};

/// Most edits accepted at once.
const MAX_EDITS: usize = 2_048;

/// Remembers how far the last list of edits was replayed.
///
/// While a user drags or paints, only the last edit of the list changes, and the ones before it can
/// be costly. The result is always the same as that of a replay from the start.
#[derive(Debug, Default)]
pub struct EditReplay(Option<Replayed>);

/// The state in front of the last edit of a list.
#[derive(Debug)]
struct Replayed {
    base: Arc<PlateLayout>,
    /// Sea level the caller gave (`km` of crust), which painted land is measured against.
    held_level_km: Option<f64>,
    /// Sea level of `base`, once a painted edit asked for it. Finding it takes time.
    base_level_km: Option<f64>,
    done: Vec<PlateEdit>,
    layout: PlateLayout,
}

impl Replayed {
    fn start(base: &Arc<PlateLayout>, held_level_km: Option<f64>) -> Self {
        Self {
            base: Arc::clone(base),
            held_level_km,
            base_level_km: None,
            done: Vec::new(),
            layout: PlateLayout::clone(base),
        }
    }

    fn frame(&mut self, edits: &[PlateEdit]) -> EditFrame {
        let paints = |edit: &PlateEdit| matches!(edit, PlateEdit::PaintContinent { .. });
        let level_km = if let Some(held) = self.held_level_km {
            held
        } else if edits.iter().any(paints) {
            *self.base_level_km.get_or_insert_with(|| {
                TectonicWorld::from_layout(PlateLayout::clone(&self.base)).sea_level_crust_km()
            })
        } else {
            // Only painting looks at it.
            OPEN_OCEAN_LEVEL_KM
        };
        EditFrame::new(&self.base, level_km)
    }

    /// Moves on to the state in front of the last of `edits`.
    fn advance(&mut self, frame: &EditFrame, edits: &[PlateEdit]) -> Result<(), EngineError> {
        if !edits.starts_with(&self.done) {
            self.done.clear();
            self.layout = PlateLayout::clone(&self.base);
        }
        let settled = &edits[..edits.len().saturating_sub(1)];
        self.layout.apply_from(frame, settled, self.done.len())?;
        if settled.len() > self.done.len() {
            self.done = settled.to_vec();
        }
        Ok(())
    }
}

impl EditReplay {
    /// Same as [`PlateLayout::edited_at`] on `base`.
    pub fn replay(
        &mut self,
        base: &Arc<PlateLayout>,
        edits: &[PlateEdit],
        sea_level_crust_km: Option<f64>,
    ) -> Result<PlateLayout, EngineError> {
        if edits.len() > MAX_EDITS {
            return Err(rejected("too many edits at once"));
        }
        let mut state = self
            .0
            .take()
            .filter(|s| Arc::ptr_eq(&s.base, base) && s.held_level_km == sea_level_crust_km)
            .unwrap_or_else(|| Replayed::start(base, sea_level_crust_km));
        let frame = state.frame(edits);
        // A list that fails before its last edit leaves nothing worth keeping.
        state.advance(&frame, edits)?;
        let mut layout = state.layout.clone();
        let done = state.done.len();
        self.0 = Some(state);
        layout.apply_from(&frame, edits, done)?;
        Ok(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{info, tilted_layout, tilted_sea_level_km};
    use super::super::{ContinentGeology, PlateMotion};
    use super::*;

    fn paint(lat_deg: f64, lon_deg: f64) -> PlateEdit {
        PlateEdit::PaintContinent {
            points: vec![[lat_deg, lon_deg]],
            width_km: 1_500.0,
            geology: ContinentGeology::Mixed,
        }
    }

    fn steer(plate: u8, bearing_deg: f64) -> PlateEdit {
        PlateEdit::SetMotion {
            plate,
            motion: PlateMotion {
                speed_cm_yr: 4.0,
                bearing_deg,
                spin_deg_per_myr: 0.0,
            },
        }
    }

    #[test]
    fn a_remembered_replay_equals_one_from_the_start() {
        let base = Arc::new(tilted_layout());
        let at = info(&base, 0);
        let remove = PlateEdit::RemoveContinent {
            plate: 0,
            lat_deg: at.lat_deg,
            lon_deg: at.lon_deg,
        };
        let turn = |turn_deg| PlateEdit::Turn { plate: 1, turn_deg };
        // Drawn on, dragged, taken back, and changed further up.
        let lists = [
            vec![],
            vec![steer(0, 10.0)],
            vec![steer(0, 10.0), paint(-40.0, 10.0)],
            vec![steer(0, 10.0), paint(-40.0, 12.0)],
            vec![steer(0, 10.0), paint(-40.0, 12.0), turn(5.0)],
            vec![steer(0, 10.0), paint(-40.0, 12.0), turn(9.0)],
            vec![steer(0, 10.0), paint(-40.0, 12.0)],
            vec![steer(0, 10.0)],
            vec![remove.clone(), turn(9.0)],
            vec![remove, turn(9.0), steer(1, 90.0)],
        ];
        for level_km in [None, Some(20.0)] {
            let mut replay = EditReplay::default();
            // Without a given level, the replay has to find that of the layout itself.
            let expected_level_km = level_km.unwrap_or_else(tilted_sea_level_km);
            for edits in &lists {
                let replayed = replay.replay(&base, edits, level_km);
                assert_eq!(replayed, base.edited_at(edits, Some(expected_level_km)));
                assert!(replayed.is_ok());
            }
        }
    }

    #[test]
    fn rejected_edits_keep_their_place_in_the_list() {
        let base = Arc::new(tilted_layout());
        let mut replay = EditReplay::default();
        let good = [steer(0, 10.0), steer(0, 20.0), steer(0, 30.0)];
        replay.replay(&base, &good, None).expect("valid edits");
        for bad_at in 0..=3 {
            let mut edits = good.to_vec();
            edits.insert(bad_at, steer(200, 0.0));
            let err = replay
                .replay(&base, &edits, None)
                .expect_err("no such plate");
            assert_eq!(err.edit_index(), Some(bad_at));
        }
        assert_eq!(replay.replay(&base, &good, None), base.edited(&good));
    }

    #[test]
    fn another_world_starts_over() {
        let mut replay = EditReplay::default();
        let edits = [steer(0, 10.0), steer(0, 20.0)];
        for seed in [1, 2] {
            let base = Arc::new(PlateLayout::blank_ocean(seed));
            let replayed = replay.replay(&base, &edits, None).expect("valid edits");
            assert_eq!(replayed, base.edited(&edits).expect("valid edits"));
        }
    }
}
