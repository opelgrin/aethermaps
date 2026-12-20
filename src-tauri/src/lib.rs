//! Thin Tauri v2 desktop shell owning the authoritative [`WorldState`], binary IPC responses,
//! and background simulation worker thread.

use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aether_engine::{
    BrushStroke, CellClimateReport, ExportRequest, HeightmapImportConfig, LayerId, NewWorldSpec,
    PlanetParams, RiverNetwork, SimConfig, SimObserver, SimProgress, SimProgressEvent, SimSummary,
    WorldMeta, WorldState,
};
use tauri::{AppHandle, Emitter, State, ipc::Response};

/// Event name emitted to the frontend with [`SimProgressEvent`] payloads.
pub const SIM_PROGRESS_EVENT: &str = "sim-progress";

/// Authoritative application state managed by Tauri.
#[derive(Debug)]
pub struct AppState {
    world: Mutex<WorldState>,
    cancel_sim: AtomicBool,
}

impl AppState {
    /// Creates a new desktop session initialized with the default demo world.
    pub fn new_default() -> Result<Self, String> {
        let world = WorldState::new_default_demo().map_err(|err| err.to_string())?;
        Ok(Self {
            world: Mutex::new(world),
            cancel_sim: AtomicBool::new(false),
        })
    }
}

struct TauriProgressObserver<'a> {
    app: &'a AppHandle,
    cancel: &'a AtomicBool,
}

impl SimObserver for TauriProgressObserver<'_> {
    fn on_progress(&mut self, progress: SimProgress) {
        let _ = self
            .app
            .emit(SIM_PROGRESS_EVENT, SimProgressEvent::from(progress));
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn get_world_meta(state: State<'_, Arc<AppState>>) -> Result<WorldMeta, String> {
    let world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    Ok(world.meta())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts owned arguments and State by value"
)]
fn fetch_layer_binary(
    state: State<'_, Arc<AppState>>,
    layer: String,
    month: Option<usize>,
) -> Result<Response, String> {
    let layer_id = LayerId::from_str(&layer).map_err(|err| err.to_string())?;
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    let binary = world
        .layer_binary(layer_id, month)
        .map_err(|err| err.to_string())?;
    Ok(Response::new(binary.bytes))
}

#[tauri::command]
async fn run_simulation(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    params: PlanetParams,
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> Result<SimSummary, String> {
    let sim_config = match (sim_width, sim_height) {
        (Some(w), Some(h)) => Some(SimConfig::new(w, h)),
        (None, None) => None,
        _ => {
            return Err(
                "sim_width and sim_height must both be provided or both omitted".to_string(),
            );
        }
    };

    // Cancel any in-flight simulation before queueing the new run on a blocking worker thread.
    state.cancel_sim.store(true, Ordering::SeqCst);
    let shared = Arc::clone(state.inner());

    tauri::async_runtime::spawn_blocking(move || {
        let mut world = shared
            .world
            .lock()
            .map_err(|_| "world state lock poisoned".to_string())?;
        shared.cancel_sim.store(false, Ordering::SeqCst);

        let mut observer = TauriProgressObserver {
            app: &app,
            cancel: &shared.cancel_sim,
        };
        world
            .run_simulation(params, sim_config, &mut observer)
            .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("simulation worker task failed: {err}"))?
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn fetch_river_network(
    state: State<'_, Arc<AppState>>,
    min_discharge_m3ps: Option<f32>,
) -> Result<RiverNetwork, String> {
    let world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world
        .river_network(min_discharge_m3ps)
        .map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn inspect_point(
    state: State<'_, Arc<AppState>>,
    lat: f64,
    lon: f64,
) -> Result<CellClimateReport, String> {
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world.inspect_point(lat, lon).map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn apply_brush(state: State<'_, Arc<AppState>>, stroke: BrushStroke) -> Result<Response, String> {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    let patch = world
        .apply_brush_patch(stroke)
        .map_err(|err| err.to_string())?;
    Ok(Response::new(patch.to_wire_bytes()))
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn undo_terrain(state: State<'_, Arc<AppState>>) -> Result<Response, String> {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    let bytes = world
        .undo_patch()
        .map_or_else(Vec::new, |patch| patch.to_wire_bytes());
    Ok(Response::new(bytes))
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn redo_terrain(state: State<'_, Arc<AppState>>) -> Result<Response, String> {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    let bytes = world
        .redo_patch()
        .map_or_else(Vec::new, |patch| patch.to_wire_bytes());
    Ok(Response::new(bytes))
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State and NewWorldSpec by value"
)]
fn create_world(state: State<'_, Arc<AppState>>, spec: NewWorldSpec) -> Result<WorldMeta, String> {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world.create_world(&spec).map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State and owned args by value"
)]
fn import_heightmap(
    state: State<'_, Arc<AppState>>,
    png_bytes: Vec<u8>,
    cfg: HeightmapImportConfig,
) -> Result<WorldMeta, String> {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world
        .import_heightmap(&png_bytes, &cfg)
        .map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn export_file(state: State<'_, Arc<AppState>>, req: ExportRequest) -> Result<(), String> {
    let world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world.export_file(&req).map_err(|err| err.to_string())
}

/// Boots the Tauri v2 desktop application.
pub fn run() {
    let app_state =
        Arc::new(AppState::new_default().expect("default demo world should initialize"));

    tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            get_world_meta,
            fetch_layer_binary,
            fetch_river_network,
            run_simulation,
            inspect_point,
            apply_brush,
            undo_terrain,
            redo_terrain,
            create_world,
            import_heightmap,
            export_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AetherMaps desktop shell");
}
