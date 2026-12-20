//! Thin Tauri v2 desktop shell owning the authoritative [`WorldState`], binary IPC responses,
//! and background simulation worker thread.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aether_engine::{
    BrushStroke, CellClimateReport, ExportReport, ExportRequest, HeightmapImportConfig, LayerId,
    NewWorldSpec, PlanetParams, RiverNetwork, SimConfig, SimObserver, SimProgress,
    SimProgressEvent, SimSummary, ViewportBookmark, WorldMeta, WorldState,
};
use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, State, ipc::Response};

/// Event name emitted to the frontend with [`SimProgressEvent`] payloads.
pub const SIM_PROGRESS_EVENT: &str = "sim-progress";
/// Event name emitted to the frontend when a native OS menu bar item is triggered.
pub const MENU_ACTION_EVENT: &str = "menu-action";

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
    reason = "tauri::command macro extracts State and owned args by value"
)]
fn rename_world(state: State<'_, Arc<AppState>>, name: String) -> Result<WorldMeta, String> {
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    Ok(world.rename_world(name))
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State and owned args by value"
)]
fn set_bookmarks(
    state: State<'_, Arc<AppState>>,
    bookmarks: Vec<ViewportBookmark>,
) -> Result<WorldMeta, String> {
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world
        .set_bookmarks(bookmarks)
        .map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State and owned args by value"
)]
fn save_project_path(state: State<'_, Arc<AppState>>, path: String) -> Result<usize, String> {
    let world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world
        .save_project_path(&PathBuf::from(path))
        .map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State and owned args by value"
)]
fn load_project_path(state: State<'_, Arc<AppState>>, path: String) -> Result<WorldMeta, String> {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let mut world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world
        .load_project_path(&PathBuf::from(path))
        .map_err(|err| err.to_string())
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "tauri::command macro extracts State by value"
)]
fn export_file(
    state: State<'_, Arc<AppState>>,
    req: ExportRequest,
) -> Result<ExportReport, String> {
    let world = state
        .world
        .lock()
        .map_err(|_| "world state lock poisoned".to_string())?;
    world.export_file(&req).map_err(|err| err.to_string())
}

fn build_native_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let new_item = MenuItemBuilder::with_id("file.new", "New Project…")
        .accelerator("CmdOrCtrl+N")
        .build(app)?;
    let open_item = MenuItemBuilder::with_id("file.open", "Open Project…")
        .accelerator("CmdOrCtrl+O")
        .build(app)?;
    let save_item = MenuItemBuilder::with_id("file.save", "Save")
        .accelerator("CmdOrCtrl+S")
        .build(app)?;
    let save_as_item = MenuItemBuilder::with_id("file.save_as", "Save As…")
        .accelerator("CmdOrCtrl+Shift+S")
        .build(app)?;
    let export_item = MenuItemBuilder::with_id("file.export", "Export Pack…")
        .accelerator("CmdOrCtrl+Shift+E")
        .build(app)?;

    let file_menu = SubmenuBuilder::new(app, "File")
        .item(&new_item)
        .item(&open_item)
        .separator()
        .item(&save_item)
        .item(&save_as_item)
        .separator()
        .item(&export_item)
        .build()?;

    let undo_item = MenuItemBuilder::with_id("edit.undo", "Undo Terrain")
        .accelerator("CmdOrCtrl+Z")
        .build(app)?;
    let redo_item = MenuItemBuilder::with_id("edit.redo", "Redo Terrain")
        .accelerator("CmdOrCtrl+Shift+Z")
        .build(app)?;

    let edit_menu = SubmenuBuilder::new(app, "Edit")
        .item(&undo_item)
        .item(&redo_item)
        .build()?;

    let sim_item = MenuItemBuilder::with_id("world.simulate", "Simulate Climate")
        .accelerator("CmdOrCtrl+Return")
        .build(app)?;
    let view_globe =
        MenuItemBuilder::with_id("view.toggle_globe", "Toggle 2D / 3D Globe").build(app)?;
    let view_zen =
        MenuItemBuilder::with_id("view.toggle_zen", "Toggle Zen Focus Mode").build(app)?;
    let shortcuts_item =
        MenuItemBuilder::with_id("help.shortcuts", "Keyboard Shortcuts").build(app)?;

    let view_menu = SubmenuBuilder::new(app, "View")
        .item(&sim_item)
        .separator()
        .item(&view_globe)
        .item(&view_zen)
        .separator()
        .item(&shortcuts_item)
        .build()?;

    #[cfg(target_os = "macos")]
    let menu = {
        let app_menu = SubmenuBuilder::new(app, "AetherMaps")
            .item(&PredefinedMenuItem::about(app, None, None)?)
            .separator()
            .item(&PredefinedMenuItem::hide(app, None)?)
            .item(&PredefinedMenuItem::hide_others(app, None)?)
            .separator()
            .item(&PredefinedMenuItem::quit(app, None)?)
            .build()?;
        MenuBuilder::new(app)
            .item(&app_menu)
            .item(&file_menu)
            .item(&edit_menu)
            .item(&view_menu)
            .build()?
    };

    #[cfg(not(target_os = "macos"))]
    let menu = {
        let _ = PredefinedMenuItem::quit;
        MenuBuilder::new(app)
            .item(&file_menu)
            .item(&edit_menu)
            .item(&view_menu)
            .build()?
    };

    Ok(menu)
}

/// Boots the Tauri v2 desktop application.
pub fn run() {
    let app_state =
        Arc::new(AppState::new_default().expect("default demo world should initialize"));

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .setup(|app| {
            let menu = build_native_menu(app.handle())?;
            app.set_menu(menu)?;
            Ok(())
        })
        .on_menu_event(|app, event| {
            let _ = app.emit(MENU_ACTION_EVENT, event.id().as_ref());
        })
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
            rename_world,
            set_bookmarks,
            save_project_path,
            load_project_path,
            export_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AetherMaps desktop shell");
}
