//! Thin Tauri v2 desktop shell owning the authoritative [`WorldState`], binary IPC responses,
//! and lock-free background simulation worker.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aether_engine::{
    BrushStroke, CellClimateReport, EngineError, ExportReport, ExportRequest,
    HeightmapImportConfig, LayerId, NewWorldSpec, PlanetParams, RiverNetwork, SimConfig,
    SimObserver, SimProgress, SimProgressEvent, SimSummary, ViewportBookmark, WorldMeta,
    WorldState, execute_simulation,
};
#[cfg(not(target_os = "macos"))]
use tauri::Manager;
use tauri::ipc::{InvokeBody, Request, Response};
#[cfg(not(target_os = "macos"))]
use tauri::menu::AboutMetadata;
use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, State};

/// Event name emitted to the frontend with [`SimProgressEvent`] payloads.
pub const SIM_PROGRESS_EVENT: &str = "sim-progress";
/// Event name emitted to the frontend when a native OS menu bar item is triggered.
pub const MENU_ACTION_EVENT: &str = "menu-action";
/// Header carrying JSON-encoded [`HeightmapImportConfig`] alongside raw PNG bytes.
const IMPORT_CONFIG_HEADER: &str = "x-aether-config";

/// Authoritative application state managed by Tauri.
#[derive(Debug)]
pub struct AppState {
    world: Mutex<WorldState>,
    sim_generation: AtomicU64,
}

impl AppState {
    /// Creates a new desktop session initialized with the default demo world.
    pub fn new_default() -> Result<Self, String> {
        let world = WorldState::new_default_demo().map_err(|err| err.to_string())?;
        Ok(Self {
            world: Mutex::new(world),
            sim_generation: AtomicU64::new(0),
        })
    }

    fn bump_sim_generation(&self) -> u64 {
        self.sim_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn with_world<T>(
        &self,
        f: impl FnOnce(&mut WorldState) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self
            .world
            .lock()
            .map_err(|_| "world state lock poisoned".to_string())?;
        f(&mut guard)
    }
}

async fn run_world_task<T, F>(state: &State<'_, Arc<AppState>>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Arc<AppState>) -> Result<T, String> + Send + 'static,
{
    let shared = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || f(&shared))
        .await
        .map_err(|err| format!("worker task failed: {err}"))?
}

fn parse_optional_sim_config(
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> Result<Option<SimConfig>, String> {
    match (sim_width, sim_height) {
        (Some(w), Some(h)) => Ok(Some(SimConfig::new(w, h))),
        (None, None) => Ok(None),
        _ => Err("sim_width and sim_height must both be provided or both omitted".to_string()),
    }
}

struct TauriProgressObserver<'a> {
    app: &'a AppHandle,
    generation: &'a AtomicU64,
    my_gen: u64,
}

impl SimObserver for TauriProgressObserver<'_> {
    fn on_progress(&mut self, progress: SimProgress) {
        if !self.is_cancelled() {
            let _ = self
                .app
                .emit(SIM_PROGRESS_EVENT, SimProgressEvent::from(progress));
        }
    }

    fn is_cancelled(&self) -> bool {
        self.generation.load(Ordering::Acquire) != self.my_gen
    }
}

#[tauri::command]
async fn get_world_meta(state: State<'_, Arc<AppState>>) -> Result<WorldMeta, String> {
    run_world_task(&state, |shared| shared.with_world(|w| Ok(w.meta()))).await
}

#[tauri::command]
async fn fetch_layer_binary(
    state: State<'_, Arc<AppState>>,
    layer: String,
    month: Option<usize>,
) -> Result<Response, String> {
    let layer_id = LayerId::from_str(&layer).map_err(|err| err.to_string())?;
    let bytes = run_world_task(&state, move |shared| {
        shared.with_world(|w| {
            w.layer_binary(layer_id, month)
                .map(|bin| bin.bytes)
                .map_err(|err| err.to_string())
        })
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn run_simulation(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    params: PlanetParams,
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> Result<SimSummary, String> {
    let sim_config = parse_optional_sim_config(sim_width, sim_height)?;
    let my_gen = state.bump_sim_generation();

    run_world_task(&state, move |shared| {
        if shared.sim_generation.load(Ordering::Acquire) != my_gen {
            return Err(EngineError::Cancelled.to_string());
        }

        // Snapshot immutable terrain/config under a short lock so compute runs lock-free.
        let snapshot = shared.with_world(|w| {
            w.prepare_simulation(params, sim_config)
                .map_err(|err| err.to_string())
        })?;

        let mut observer = TauriProgressObserver {
            app: &app,
            generation: &shared.sim_generation,
            my_gen,
        };
        let output = execute_simulation(&snapshot, &mut observer).map_err(|err| err.to_string())?;

        // Commit only if no newer simulation or terrain mutation superseded this generation.
        shared.with_world(|w| {
            if shared.sim_generation.load(Ordering::Acquire) != my_gen {
                return Err(EngineError::Cancelled.to_string());
            }
            Ok(w.commit_simulation(output))
        })
    })
    .await
}

#[tauri::command]
async fn set_planet_params(
    state: State<'_, Arc<AppState>>,
    params: PlanetParams,
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> Result<WorldMeta, String> {
    let sim_config = parse_optional_sim_config(sim_width, sim_height)?;
    run_world_task(&state, move |shared| {
        shared.with_world(|w| {
            w.set_planet_params(params, sim_config)
                .map_err(|err| err.to_string())
        })
    })
    .await
}

#[tauri::command]
async fn fetch_river_network(
    state: State<'_, Arc<AppState>>,
    min_discharge_m3ps: Option<f32>,
) -> Result<RiverNetwork, String> {
    run_world_task(&state, move |shared| {
        shared.with_world(|w| {
            w.river_network(min_discharge_m3ps)
                .map_err(|err| err.to_string())
        })
    })
    .await
}

#[tauri::command]
async fn inspect_point(
    state: State<'_, Arc<AppState>>,
    lat: f64,
    lon: f64,
) -> Result<CellClimateReport, String> {
    run_world_task(&state, move |shared| {
        shared.with_world(|w| w.inspect_point(lat, lon).map_err(|err| err.to_string()))
    })
    .await
}

#[tauri::command]
async fn apply_brush(
    state: State<'_, Arc<AppState>>,
    stroke: BrushStroke,
) -> Result<Response, String> {
    let bytes = run_world_task(&state, move |shared| {
        shared.bump_sim_generation();
        shared.with_world(|w| {
            w.apply_brush_patch(stroke)
                .map(|patch| patch.to_wire_bytes())
                .map_err(|err| err.to_string())
        })
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn undo_terrain(state: State<'_, Arc<AppState>>) -> Result<Response, String> {
    let bytes = run_world_task(&state, |shared| {
        shared.bump_sim_generation();
        shared.with_world(|w| {
            Ok(w.undo_patch()
                .map_or_else(Vec::new, |patch| patch.to_wire_bytes()))
        })
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn redo_terrain(state: State<'_, Arc<AppState>>) -> Result<Response, String> {
    let bytes = run_world_task(&state, |shared| {
        shared.bump_sim_generation();
        shared.with_world(|w| {
            Ok(w.redo_patch()
                .map_or_else(Vec::new, |patch| patch.to_wire_bytes()))
        })
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn create_world(
    state: State<'_, Arc<AppState>>,
    spec: NewWorldSpec,
) -> Result<WorldMeta, String> {
    run_world_task(&state, move |shared| {
        shared.bump_sim_generation();
        shared.with_world(|w| w.create_world(&spec).map_err(|err| err.to_string()))
    })
    .await
}

/// Imports an 8-bit or 16-bit PNG heightmap sent as raw binary IPC bytes (`InvokeBody::Raw`)
/// with JSON [`HeightmapImportConfig`] passed in the `x-aether-config` request header.
#[tauri::command]
async fn import_heightmap(
    state: State<'_, Arc<AppState>>,
    request: Request<'_>,
) -> Result<WorldMeta, String> {
    let raw_cfg = request
        .headers()
        .get(IMPORT_CONFIG_HEADER)
        .ok_or_else(|| format!("missing `{IMPORT_CONFIG_HEADER}` header"))?
        .to_str()
        .map_err(|_| format!("invalid UTF-8 in `{IMPORT_CONFIG_HEADER}` header"))?;
    let cfg: HeightmapImportConfig = serde_json::from_str(raw_cfg)
        .map_err(|err| format!("invalid heightmap import config JSON: {err}"))?;

    let png_bytes = match request.body() {
        InvokeBody::Raw(bytes) => bytes.clone(),
        InvokeBody::Json(_) => {
            return Err("import_heightmap requires raw binary PNG payload".to_string());
        }
    };

    run_world_task(&state, move |shared| {
        shared.bump_sim_generation();
        shared.with_world(|w| {
            w.import_heightmap(&png_bytes, &cfg)
                .map_err(|err| err.to_string())
        })
    })
    .await
}

#[tauri::command]
async fn rename_world(state: State<'_, Arc<AppState>>, name: String) -> Result<WorldMeta, String> {
    run_world_task(&state, move |shared| {
        shared.with_world(|w| Ok(w.rename_world(name)))
    })
    .await
}

#[tauri::command]
async fn set_bookmarks(
    state: State<'_, Arc<AppState>>,
    bookmarks: Vec<ViewportBookmark>,
) -> Result<WorldMeta, String> {
    run_world_task(&state, move |shared| {
        shared.with_world(|w| w.set_bookmarks(bookmarks).map_err(|err| err.to_string()))
    })
    .await
}

#[tauri::command]
async fn save_project_path(state: State<'_, Arc<AppState>>, path: String) -> Result<usize, String> {
    run_world_task(&state, move |shared| {
        shared.with_world(|w| {
            w.save_project_path(&PathBuf::from(&path))
                .map_err(|err| err.to_string())
        })
    })
    .await
}

#[tauri::command]
async fn load_project_path(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<WorldMeta, String> {
    run_world_task(&state, move |shared| {
        shared.bump_sim_generation();
        shared.with_world(|w| {
            w.load_project_path(&PathBuf::from(&path))
                .map_err(|err| err.to_string())
        })
    })
    .await
}

#[tauri::command]
async fn export_file(
    state: State<'_, Arc<AppState>>,
    req: ExportRequest,
) -> Result<ExportReport, String> {
    run_world_task(&state, move |shared| {
        shared.with_world(|w| w.export_file(&req).map_err(|err| err.to_string()))
    })
    .await
}

/// Menu id for the Windows/Linux "Exit"/"Quit" item (handled natively, never sent to the UI).
#[cfg(not(target_os = "macos"))]
const MENU_QUIT_ID: &str = "app.quit";

/// Builds the native menu following each platform's conventions.
///
/// Every custom action id is shared across platforms and forwarded to the UI via
/// [`MENU_ACTION_EVENT`]; only placement, labels and a few accelerators differ:
/// - **macOS:** app menu (About/Hide/Quit), Edit with native Cut/Copy/Paste/Select All (required
///   for clipboard shortcuts inside the webview), full screen, Window and Help menus.
/// - **Windows / Linux:** window menu bar with Alt mnemonics, Exit (Windows) or Quit Ctrl+Q
///   (Linux) at the end of File, Ctrl+Y redo on Windows, and About under Help.
fn build_native_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let new_item = MenuItemBuilder::with_id("file.new", "&New Project…")
        .accelerator("CmdOrCtrl+N")
        .build(app)?;
    let open_item = MenuItemBuilder::with_id("file.open", "&Open Project…")
        .accelerator("CmdOrCtrl+O")
        .build(app)?;
    let save_item = MenuItemBuilder::with_id("file.save", "&Save")
        .accelerator("CmdOrCtrl+S")
        .build(app)?;
    let save_as_item = MenuItemBuilder::with_id("file.save_as", "Save &As…")
        .accelerator("CmdOrCtrl+Shift+S")
        .build(app)?;
    let export_item = MenuItemBuilder::with_id("file.export", "&Export Pack…")
        .accelerator("CmdOrCtrl+Shift+E")
        .build(app)?;

    let file_builder = SubmenuBuilder::new(app, "&File")
        .item(&new_item)
        .item(&open_item)
        .separator()
        .item(&save_item)
        .item(&save_as_item)
        .separator()
        .item(&export_item);

    #[cfg(not(target_os = "macos"))]
    let file_builder = {
        #[cfg(target_os = "windows")]
        let quit_item = MenuItemBuilder::with_id(MENU_QUIT_ID, "E&xit").build(app)?;
        #[cfg(not(target_os = "windows"))]
        let quit_item = MenuItemBuilder::with_id(MENU_QUIT_ID, "&Quit")
            .accelerator("Ctrl+Q")
            .build(app)?;
        file_builder.separator().item(&quit_item)
    };
    let file_menu = file_builder.build()?;

    // Windows users expect Ctrl+Y; macOS and GNOME/KDE use Shift+Cmd/Ctrl+Z.
    #[cfg(target_os = "windows")]
    let redo_accelerator = "Ctrl+Y";
    #[cfg(not(target_os = "windows"))]
    let redo_accelerator = "CmdOrCtrl+Shift+Z";

    let undo_item = MenuItemBuilder::with_id("edit.undo", "&Undo Terrain")
        .accelerator("CmdOrCtrl+Z")
        .build(app)?;
    let redo_item = MenuItemBuilder::with_id("edit.redo", "&Redo Terrain")
        .accelerator(redo_accelerator)
        .build(app)?;

    let edit_builder = SubmenuBuilder::new(app, "&Edit")
        .item(&undo_item)
        .item(&redo_item);

    // WKWebView only receives ⌘X/⌘C/⌘V/⌘A when the menu routes them to the first responder.
    #[cfg(target_os = "macos")]
    let edit_builder = edit_builder
        .separator()
        .item(&PredefinedMenuItem::cut(app, None)?)
        .item(&PredefinedMenuItem::copy(app, None)?)
        .item(&PredefinedMenuItem::paste(app, None)?)
        .item(&PredefinedMenuItem::select_all(app, None)?);
    let edit_menu = edit_builder.build()?;

    let sim_item = MenuItemBuilder::with_id("world.simulate", "&Simulate Climate")
        .accelerator("CmdOrCtrl+Return")
        .build(app)?;
    let view_globe =
        MenuItemBuilder::with_id("view.toggle_globe", "Toggle 2D / 3D &Globe").build(app)?;
    let view_zen =
        MenuItemBuilder::with_id("view.toggle_zen", "Toggle &Zen Focus Mode").build(app)?;

    let view_builder = SubmenuBuilder::new(app, "&View")
        .item(&sim_item)
        .separator()
        .item(&view_globe)
        .item(&view_zen);

    #[cfg(target_os = "macos")]
    let view_builder = view_builder
        .separator()
        .item(&PredefinedMenuItem::fullscreen(app, None)?);
    let view_menu = view_builder.build()?;

    let shortcuts_item =
        MenuItemBuilder::with_id("help.shortcuts", "&Keyboard Shortcuts").build(app)?;
    let help_builder = SubmenuBuilder::new(app, "&Help").item(&shortcuts_item);

    // Windows/GTK only show the About dialog when metadata is provided.
    #[cfg(not(target_os = "macos"))]
    let help_builder = {
        let package = app.package_info();
        let metadata = AboutMetadata {
            name: Some(package.name.clone()),
            version: Some(package.version.to_string()),
            ..Default::default()
        };
        help_builder.separator().item(&PredefinedMenuItem::about(
            app,
            Some("&About AetherMaps"),
            Some(metadata),
        )?)
    };
    let help_menu = help_builder.build()?;

    #[cfg(target_os = "macos")]
    let menu = {
        let app_menu = SubmenuBuilder::new(app, "AetherMaps")
            .item(&PredefinedMenuItem::about(app, None, None)?)
            .separator()
            .item(&PredefinedMenuItem::hide(app, None)?)
            .item(&PredefinedMenuItem::hide_others(app, None)?)
            .item(&PredefinedMenuItem::show_all(app, None)?)
            .separator()
            .item(&PredefinedMenuItem::quit(app, None)?)
            .build()?;
        let window_menu = SubmenuBuilder::new(app, "Window")
            .item(&PredefinedMenuItem::minimize(app, None)?)
            .item(&PredefinedMenuItem::zoom(app, None)?)
            .separator()
            .item(&PredefinedMenuItem::bring_all_to_front(app, None)?)
            .build()?;
        window_menu.set_as_windows_menu_for_nsapp()?;
        help_menu.set_as_help_menu_for_nsapp()?;
        MenuBuilder::new(app)
            .item(&app_menu)
            .item(&file_menu)
            .item(&edit_menu)
            .item(&view_menu)
            .item(&window_menu)
            .item(&help_menu)
            .build()?
    };

    #[cfg(not(target_os = "macos"))]
    let menu = MenuBuilder::new(app)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&view_menu)
        .item(&help_menu)
        .build()?;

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
            // Closing the window (rather than `exit`) keeps any future close-requested guard
            // (e.g. unsaved-changes prompt) in the loop, matching Alt+F4 / title-bar close.
            #[cfg(not(target_os = "macos"))]
            if event.id() == MENU_QUIT_ID {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.close();
                }
                return;
            }
            let _ = app.emit(MENU_ACTION_EVENT, event.id().as_ref());
        })
        .invoke_handler(tauri::generate_handler![
            get_world_meta,
            fetch_layer_binary,
            fetch_river_network,
            run_simulation,
            set_planet_params,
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
