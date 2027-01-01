//! Thin Tauri v2 desktop shell exposing the engine's [`WorldSession`] over binary IPC with a
//! lock-free background simulation worker.

mod shortcuts;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use aether_engine::realms::{
    RealmEdit, RealmSettings, RegionFocus, RegionalEdit, RegionalRealmSettings,
};
use aether_engine::regional::RegionFrame;
use aether_engine::{
    BrushStroke, CODE_BAD_REQUEST, CODE_INTERNAL, CellClimateReport, EngineError, ErosionRunResult,
    ErrorPayload, ExportReport, ExportRequest, GlobalErosionConfig, HeightmapImportConfig, LayerId,
    LayoutPreviewRequest, NewWorldSpec, PlanetParams, PlateEditRequest, PlatePreviewRequest,
    RegionMap, RegionRealmsView, RegionSpec, RiverNetwork, SimConfig, SimSummary,
    TerrainPreviewRequest, ViewportBookmark, WorldMeta, WorldSession, WorldState,
    generate_layout_preview_wire, generate_terrain_preview_wire, has_extension,
};
use tauri::Manager;
use tauri::ipc::{InvokeBody, Request, Response};
#[cfg(not(target_os = "macos"))]
use tauri::menu::AboutMetadata;
use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, State};

use crate::shortcuts::Shortcuts;

/// Event name emitted to the frontend with [`aether_engine::SimProgressEvent`] payloads.
pub const SIM_PROGRESS_EVENT: &str = "sim-progress";
/// Event name emitted to the frontend with [`aether_engine::ErosionProgress`] payloads.
pub const EROSION_PROGRESS_EVENT: &str = "erosion-progress";
/// Event name emitted to the frontend with [`aether_engine::WorldBuildProgress`] payloads.
pub const WORLD_BUILD_PROGRESS_EVENT: &str = "world-build-progress";
/// Event name emitted to the frontend with [`aether_engine::RegionProgress`] payloads.
pub const REGION_PROGRESS_EVENT: &str = "region-progress";
/// Event name emitted to the frontend with [`aether_engine::RealmsProgress`] payloads.
pub const REALMS_PROGRESS_EVENT: &str = "realms-progress";
/// Event name emitted to the frontend when a native OS menu bar item is triggered.
pub const MENU_ACTION_EVENT: &str = "menu-action";
/// Event name emitted when the OS asks an already-running app to open a `.aether` file.
pub const OPEN_FILE_EVENT: &str = "open-file-requested";
/// Header carrying JSON-encoded [`HeightmapImportConfig`] alongside raw PNG bytes.
const IMPORT_CONFIG_HEADER: &str = "x-aether-config";

/// Holds a `.aether` path supplied via CLI argument or macOS cold-launch open-with event until
/// the frontend calls `take_launch_open_path`.
#[derive(Default)]
struct PendingOpenFile(Mutex<Option<PathBuf>>);

fn is_aether_file(path: &Path) -> bool {
    has_extension(path, "aether")
}

/// Extracts the first `.aether` project path passed on the command line (skipping `argv[0]` and
/// flags such as `-...`). Used for Windows/Linux double-click and "Open with" launches.
fn extract_aether_path_from_args(args: impl IntoIterator<Item = String>) -> Option<PathBuf> {
    args.into_iter().skip(1).find_map(|arg| {
        if arg.starts_with('-') {
            return None;
        }
        let path = PathBuf::from(arg);
        is_aether_file(&path).then_some(path)
    })
}

#[cfg(target_os = "macos")]
fn queue_or_emit_open_file(app: &AppHandle, path: &Path) {
    if !is_aether_file(path) {
        return;
    }
    if let Some(pending) = app.try_state::<PendingOpenFile>()
        && let Ok(mut slot) = pending.0.lock()
    {
        *slot = Some(path.to_path_buf());
    }
    let _ = app.emit(OPEN_FILE_EVENT, path.to_string_lossy().into_owned());
}

type SessionState<'a> = State<'a, Arc<WorldSession>>;

/// Error returned by every command: serialized as `{ code, message }` so the UI can branch on the
/// stable `code` and only display `message`.
#[derive(Debug, serde::Serialize)]
#[serde(transparent)]
pub struct CommandError(ErrorPayload);

impl CommandError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self(ErrorPayload::new(CODE_BAD_REQUEST, message))
    }

    fn internal(message: impl Into<String>) -> Self {
        Self(ErrorPayload::new(CODE_INTERNAL, message))
    }
}

impl From<EngineError> for CommandError {
    fn from(err: EngineError) -> Self {
        Self(ErrorPayload::from(err))
    }
}

type CommandResult<T> = Result<T, CommandError>;

/// Runs blocking engine work for one IPC command on the blocking thread pool.
async fn run_session_task<T, F>(state: &SessionState<'_>, f: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&WorldSession) -> Result<T, EngineError> + Send + 'static,
{
    let shared = Arc::clone(state.inner());
    run_blocking(move || f(&shared)).await
}

/// Runs blocking engine work that needs no session state on the blocking thread pool.
async fn run_blocking<T, F>(f: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, EngineError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || f().map_err(CommandError::from))
        .await
        .map_err(|err| CommandError::internal(format!("worker task failed: {err}")))?
}

/// Read-or-metadata command that leaves any in-flight simulation running.
async fn world_cmd<T, F>(state: &SessionState<'_>, f: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut WorldState) -> Result<T, EngineError> + Send + 'static,
{
    run_session_task(state, move |session| session.with_world(f)).await
}

/// Terrain-changing command that cancels any in-flight simulation first.
async fn terrain_cmd<T, F>(state: &SessionState<'_>, f: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut WorldState) -> Result<T, EngineError> + Send + 'static,
{
    run_session_task(state, move |session| session.mutate_terrain(f)).await
}

/// Command that opens another world, cancelling any in-flight simulation or world build first.
async fn replace_cmd<T, F>(state: &SessionState<'_>, f: F) -> CommandResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut WorldState) -> Result<T, EngineError> + Send + 'static,
{
    run_session_task(state, move |session| session.replace_world(f)).await
}

#[tauri::command]
async fn get_world_meta(state: SessionState<'_>) -> CommandResult<WorldMeta> {
    world_cmd(&state, |w| Ok(w.meta())).await
}

#[tauri::command]
async fn fetch_layer_binary(
    state: SessionState<'_>,
    layer: String,
    month: Option<usize>,
) -> CommandResult<Response> {
    let layer_id = LayerId::from_str(&layer)?;
    let bytes = world_cmd(&state, move |w| w.layer_wire_bytes(layer_id, month)).await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn run_simulation(
    app: AppHandle,
    state: SessionState<'_>,
    params: PlanetParams,
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> CommandResult<SimSummary> {
    let sim_config = SimConfig::from_optional(sim_width, sim_height)?;
    run_session_task(&state, move |session| {
        session.run_simulation(params, sim_config, |event| {
            let _ = app.emit(SIM_PROGRESS_EVENT, event);
        })
    })
    .await
}

#[tauri::command]
async fn run_global_erosion(
    app: AppHandle,
    state: SessionState<'_>,
    config: GlobalErosionConfig,
) -> CommandResult<ErosionRunResult> {
    run_session_task(&state, move |session| {
        session.run_global_erosion(config, |progress| {
            let _ = app.emit(EROSION_PROGRESS_EVENT, progress);
        })
    })
    .await
}

#[tauri::command]
async fn set_planet_params(
    state: SessionState<'_>,
    params: PlanetParams,
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> CommandResult<WorldMeta> {
    let sim_config = SimConfig::from_optional(sim_width, sim_height)?;
    world_cmd(&state, move |w| w.set_planet_params(params, sim_config)).await
}

#[tauri::command]
async fn fetch_river_network(
    state: SessionState<'_>,
    min_discharge_m3ps: Option<f32>,
) -> CommandResult<RiverNetwork> {
    world_cmd(&state, move |w| w.river_network(min_discharge_m3ps)).await
}

/// Lines, cities, and lands of the political map; see `WorldState::realms_wire_bytes`.
#[tauri::command]
async fn fetch_realms(state: SessionState<'_>) -> CommandResult<Response> {
    let bytes = world_cmd(&state, |w| w.realms_wire_bytes()).await?;
    Ok(Response::new(bytes))
}

/// Makes a new political map, with the defaults of the engine if there are no `settings`.
#[tauri::command]
async fn generate_realms(
    app: AppHandle,
    state: SessionState<'_>,
    settings: Option<RealmSettings>,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.generate_realms(settings.unwrap_or_default(), None, |progress| {
            let _ = app.emit(REALMS_PROGRESS_EVENT, progress);
        })
    })
    .await
}

/// Redoes the political map on the current simulation, keeping its cities and realms.
#[tauri::command]
async fn update_realms(app: AppHandle, state: SessionState<'_>) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.update_realms(|progress| {
            let _ = app.emit(REALMS_PROGRESS_EVENT, progress);
        })
    })
    .await
}

/// Applies one edit of the user to the political map, which takes a while if land moves with it.
#[tauri::command]
async fn edit_realms(
    app: AppHandle,
    state: SessionState<'_>,
    edit: RealmEdit,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.edit_realms(&edit, |progress| {
            let _ = app.emit(REALMS_PROGRESS_EVENT, progress);
        })
    })
    .await
}

#[tauri::command]
async fn undo_realms(state: SessionState<'_>) -> CommandResult<WorldMeta> {
    run_session_task(&state, WorldSession::undo_realms).await
}

#[tauri::command]
async fn redo_realms(state: SessionState<'_>) -> CommandResult<WorldMeta> {
    run_session_task(&state, WorldSession::redo_realms).await
}

/// Stops the political map being made, if any; the world keeps the one it has.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri extracts `State<'_, T>` by value for commands"
)]
fn cancel_realms(state: SessionState<'_>) {
    state.cancel_realms();
}

#[tauri::command]
async fn inspect_point(
    state: SessionState<'_>,
    lat: f64,
    lon: f64,
) -> CommandResult<CellClimateReport> {
    world_cmd(&state, move |w| w.inspect_point(lat, lon)).await
}

#[tauri::command]
async fn apply_brush(state: SessionState<'_>, stroke: BrushStroke) -> CommandResult<Response> {
    let bytes = terrain_cmd(&state, move |w| w.apply_brush_wire_bytes(stroke)).await?;
    Ok(Response::new(bytes))
}

/// Shared Undo/Redo handler: returns the dirty patch bytes, or an empty body if nothing changed.
async fn undo_redo(state: SessionState<'_>, redo: bool) -> CommandResult<Response> {
    let bytes = terrain_cmd(&state, move |w| {
        let patch = if redo {
            w.redo_wire_bytes()
        } else {
            w.undo_wire_bytes()
        };
        Ok(patch.unwrap_or_default())
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn undo_terrain(state: SessionState<'_>) -> CommandResult<Response> {
    undo_redo(state, false).await
}

#[tauri::command]
async fn redo_terrain(state: SessionState<'_>) -> CommandResult<Response> {
    undo_redo(state, true).await
}

#[tauri::command]
async fn preview_terrain(req: TerrainPreviewRequest) -> CommandResult<Response> {
    let bytes = run_blocking(move || generate_terrain_preview_wire(&req)).await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn preview_layout(req: LayoutPreviewRequest) -> CommandResult<Response> {
    let bytes = run_blocking(move || generate_layout_preview_wire(&req)).await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn create_world(
    app: AppHandle,
    state: SessionState<'_>,
    spec: NewWorldSpec,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.create_world(&spec, |progress| {
            let _ = app.emit(WORLD_BUILD_PROGRESS_EVENT, progress);
        })
    })
    .await
}

#[tauri::command]
async fn preview_plates(
    state: SessionState<'_>,
    req: PlatePreviewRequest,
) -> CommandResult<Response> {
    let bytes = run_session_task(&state, move |session| session.preview_plates(&req)).await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn rebuild_plates(
    app: AppHandle,
    state: SessionState<'_>,
    req: PlateEditRequest,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.rebuild_plates(&req, |progress| {
            let _ = app.emit(WORLD_BUILD_PROGRESS_EVENT, progress);
        })
    })
    .await
}

/// Stops the world being created or rebuilt, if any; the open project stays as it is.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri extracts `State<'_, T>` by value for commands"
)]
fn cancel_create_world(state: SessionState<'_>) {
    state.cancel_world_build();
}

/// Makes a regional map of the open world and opens it.
#[tauri::command]
async fn create_region(
    app: AppHandle,
    state: SessionState<'_>,
    spec: RegionSpec,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.create_region(spec, |progress| {
            let _ = app.emit(REGION_PROGRESS_EVENT, progress);
        })
    })
    .await
}

/// Reopens a saved regional map, recalculating its rivers, climate, and biomes.
#[tauri::command]
async fn open_region(state: SessionState<'_>, id: String) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| session.open_region(&id)).await
}

/// Rebuilds a saved regional map from the current simulation, keeping its ID and name.
#[tauri::command]
async fn update_region(
    app: AppHandle,
    state: SessionState<'_>,
    id: String,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.update_region(&id, |progress| {
            let _ = app.emit(REGION_PROGRESS_EVENT, progress);
        })
    })
    .await
}

/// Renames a saved regional map.
#[tauri::command]
async fn rename_region(
    state: SessionState<'_>,
    id: String,
    name: String,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| session.rename_region(&id, &name)).await
}

/// Exports the currently open regional map to disk.
#[tauri::command]
async fn export_region_file(
    state: SessionState<'_>,
    req: ExportRequest,
) -> CommandResult<ExportReport> {
    run_session_task(&state, move |session| {
        session.with_region(|r| r.export_file(&req))
    })
    .await
}

/// Deletes a saved regional map, closing it if it is currently open.
#[tauri::command]
async fn delete_region(state: SessionState<'_>, id: String) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| session.delete_region(&id)).await
}

/// Stops the regional map being made, if any; the open one stays as it is.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri extracts `State<'_, T>` by value for commands"
)]
fn cancel_create_region(state: SessionState<'_>) {
    state.cancel_region();
}

/// Reads bytes from the open regional map.
async fn region_bytes<F>(state: &SessionState<'_>, f: F) -> CommandResult<Response>
where
    F: FnOnce(&RegionMap) -> Result<Vec<u8>, EngineError> + Send + 'static,
{
    let bytes = run_session_task(state, move |session| session.with_region(f)).await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn fetch_region_layer(
    state: SessionState<'_>,
    layer: String,
    month: Option<usize>,
) -> CommandResult<Response> {
    let layer_id = LayerId::from_str(&layer)?;
    let bytes = run_session_task(&state, move |session| {
        session.region_layer_wire_bytes(layer_id, month)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
async fn region_frame_from_focus(
    state: SessionState<'_>,
    focus: RegionFocus,
) -> CommandResult<RegionFrame> {
    run_session_task(&state, move |session| session.frame_for_focus(focus)).await
}

#[tauri::command]
async fn fetch_region_realms(state: SessionState<'_>) -> CommandResult<Option<RegionRealmsView>> {
    run_session_task(&state, WorldSession::region_realms_view).await
}

#[tauri::command]
async fn generate_region_realms(
    state: SessionState<'_>,
    settings: Option<RegionalRealmSettings>,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| {
        session.generate_region_realms(settings.unwrap_or_default())
    })
    .await
}

#[tauri::command]
async fn update_region_realms(state: SessionState<'_>) -> CommandResult<WorldMeta> {
    run_session_task(&state, WorldSession::update_region_realms).await
}

#[tauri::command]
async fn edit_region_realms(
    state: SessionState<'_>,
    edit: RegionalEdit,
) -> CommandResult<WorldMeta> {
    run_session_task(&state, move |session| session.edit_region_realms(edit)).await
}

#[tauri::command]
async fn undo_region_realms(state: SessionState<'_>) -> CommandResult<WorldMeta> {
    run_session_task(&state, WorldSession::undo_region_realms).await
}

#[tauri::command]
async fn redo_region_realms(state: SessionState<'_>) -> CommandResult<WorldMeta> {
    run_session_task(&state, WorldSession::redo_region_realms).await
}

#[tauri::command]
async fn fetch_region_cover(state: SessionState<'_>) -> CommandResult<Response> {
    region_bytes(&state, |r| Ok(r.cover_wire_bytes())).await
}

#[tauri::command]
async fn fetch_region_rivers(state: SessionState<'_>) -> CommandResult<Response> {
    region_bytes(&state, |r| Ok(r.rivers_wire_bytes())).await
}

#[tauri::command]
async fn inspect_region_point(
    state: SessionState<'_>,
    lat: f64,
    lon: f64,
) -> CommandResult<CellClimateReport> {
    run_session_task(&state, move |session| {
        session.with_region(|r| r.inspect_point(lat, lon))
    })
    .await
}

/// Imports an 8-bit or 16-bit PNG heightmap sent as raw binary IPC bytes (`InvokeBody::Raw`)
/// with JSON [`HeightmapImportConfig`] passed in the `x-aether-config` request header.
#[tauri::command]
async fn import_heightmap(
    state: SessionState<'_>,
    request: Request<'_>,
) -> CommandResult<WorldMeta> {
    let raw_cfg = request
        .headers()
        .get(IMPORT_CONFIG_HEADER)
        .ok_or_else(|| {
            CommandError::bad_request(format!("missing `{IMPORT_CONFIG_HEADER}` header"))
        })?
        .to_str()
        .map_err(|_| {
            CommandError::bad_request(format!("invalid UTF-8 in `{IMPORT_CONFIG_HEADER}` header"))
        })?;
    let cfg: HeightmapImportConfig = serde_json::from_str(raw_cfg).map_err(|err| {
        CommandError::bad_request(format!("invalid heightmap import config JSON: {err}"))
    })?;

    let png_bytes = match request.body() {
        InvokeBody::Raw(bytes) => bytes.clone(),
        InvokeBody::Json(_) => {
            return Err(CommandError::bad_request(
                "import_heightmap requires raw binary PNG payload",
            ));
        }
    };

    replace_cmd(&state, move |w| w.import_heightmap(&png_bytes, &cfg)).await
}

#[tauri::command]
async fn rename_world(state: SessionState<'_>, name: String) -> CommandResult<WorldMeta> {
    world_cmd(&state, move |w| Ok(w.rename_world(name))).await
}

#[tauri::command]
async fn set_bookmarks(
    state: SessionState<'_>,
    bookmarks: Vec<ViewportBookmark>,
) -> CommandResult<WorldMeta> {
    world_cmd(&state, move |w| w.set_bookmarks(bookmarks)).await
}

#[tauri::command]
async fn save_project_path(state: SessionState<'_>, path: String) -> CommandResult<usize> {
    world_cmd(&state, move |w| w.save_project_path(&PathBuf::from(&path))).await
}

#[tauri::command]
async fn load_project_path(state: SessionState<'_>, path: String) -> CommandResult<WorldMeta> {
    replace_cmd(&state, move |w| w.load_project_path(&PathBuf::from(&path))).await
}

#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri extracts `State<'_, T>` by value for commands"
)]
fn take_launch_open_path(pending: State<'_, PendingOpenFile>) -> Option<String> {
    pending
        .0
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .map(|path| path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn export_file(state: SessionState<'_>, req: ExportRequest) -> CommandResult<ExportReport> {
    world_cmd(&state, move |w| w.export_file(&req)).await
}

/// Menu id for the Windows/Linux "Exit"/"Quit" item (handled natively, never sent to the UI).
#[cfg(not(target_os = "macos"))]
const MENU_QUIT_ID: &str = "app.quit";

fn build_file_menu(
    app: &AppHandle,
    shortcuts: &Shortcuts,
) -> tauri::Result<tauri::menu::Submenu<tauri::Wry>> {
    let new_item = MenuItemBuilder::with_id("file.new", "&New Project…")
        .accelerator(shortcuts.new.accelerator())
        .build(app)?;
    let open_item = MenuItemBuilder::with_id("file.open", "&Open Project…")
        .accelerator(shortcuts.open.accelerator())
        .build(app)?;
    let save_item = MenuItemBuilder::with_id("file.save", "&Save")
        .accelerator(shortcuts.save.accelerator())
        .build(app)?;
    let save_as_item = MenuItemBuilder::with_id("file.save_as", "Save &As…")
        .accelerator(shortcuts.save_as.accelerator())
        .build(app)?;
    let export_item = MenuItemBuilder::with_id("file.export", "&Export Pack…")
        .accelerator(shortcuts.export.accelerator())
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
    file_builder.build()
}

fn preferences_item(
    app: &AppHandle,
    shortcuts: &Shortcuts,
) -> tauri::Result<tauri::menu::MenuItem<tauri::Wry>> {
    MenuItemBuilder::with_id("app.preferences", "Preferences…")
        .accelerator(shortcuts.preferences.accelerator())
        .build(app)
}

fn build_edit_menu(
    app: &AppHandle,
    shortcuts: &Shortcuts,
) -> tauri::Result<tauri::menu::Submenu<tauri::Wry>> {
    let undo_item = MenuItemBuilder::with_id("edit.undo", "&Undo")
        .accelerator(shortcuts.undo.accelerator())
        .build(app)?;
    let redo_item = MenuItemBuilder::with_id("edit.redo", "&Redo")
        .accelerator(shortcuts.redo.accelerator())
        .build(app)?;

    let edit_builder = SubmenuBuilder::new(app, "&Edit")
        .item(&undo_item)
        .item(&redo_item);

    #[cfg(not(target_os = "macos"))]
    let edit_builder = edit_builder
        .separator()
        .item(&preferences_item(app, shortcuts)?);

    // WKWebView only receives ⌘X/⌘C/⌘V/⌘A when the menu routes them to the first responder.
    #[cfg(target_os = "macos")]
    let edit_builder = edit_builder
        .separator()
        .item(&PredefinedMenuItem::cut(app, None)?)
        .item(&PredefinedMenuItem::copy(app, None)?)
        .item(&PredefinedMenuItem::paste(app, None)?)
        .item(&PredefinedMenuItem::select_all(app, None)?);
    edit_builder.build()
}

fn build_view_menu(
    app: &AppHandle,
    shortcuts: &Shortcuts,
) -> tauri::Result<tauri::menu::Submenu<tauri::Wry>> {
    let sim_item = MenuItemBuilder::with_id("world.simulate", "&Simulate Climate")
        .accelerator(shortcuts.simulate.accelerator())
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
    view_builder.build()
}

fn build_help_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Submenu<tauri::Wry>> {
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
    help_builder.build()
}

/// Builds the native menu following each platform's conventions.
///
/// Every custom action id is shared across platforms and forwarded to the UI via
/// [`MENU_ACTION_EVENT`]; only placement, labels and a few accelerators differ:
/// - **macOS:** app menu (About/Hide/Quit), Edit with native Cut/Copy/Paste/Select All (required
///   for clipboard shortcuts inside the webview), full screen, Window and Help menus.
/// - **Windows / Linux:** window menu bar with Alt mnemonics, Exit (Windows) or Quit Ctrl+Q
///   (Linux) at the end of File, Ctrl+Y redo on Windows, and About under Help.
fn build_native_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    // Accelerators are shared with the UI, including Windows' Ctrl+Y redo.
    let shortcuts = Shortcuts::load()?;
    let file_menu = build_file_menu(app, &shortcuts)?;
    let edit_menu = build_edit_menu(app, &shortcuts)?;
    let view_menu = build_view_menu(app, &shortcuts)?;
    let help_menu = build_help_menu(app)?;

    #[cfg(target_os = "macos")]
    let menu = {
        let app_menu = SubmenuBuilder::new(app, "AetherMaps")
            .item(&PredefinedMenuItem::about(app, None, None)?)
            .separator()
            .item(&preferences_item(app, &shortcuts)?)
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
    let world = WorldState::new_default_demo().expect("default demo world should initialize");
    let app_state = Arc::new(WorldSession::new(world));
    let pending_open = PendingOpenFile(Mutex::new(extract_aether_path_from_args(std::env::args())));

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .manage(pending_open)
        .setup(|app| {
            let menu = build_native_menu(app.handle())?;
            app.set_menu(menu)?;
            if let Some(window) = app.get_webview_window("main")
                && matches!(window.theme(), Ok(tauri::Theme::Light))
            {
                // Match Atlas Plate (`--aether-canvas: #dcd7cd`) before the WebView paints.
                let _ = window.set_background_color(Some(tauri::window::Color(220, 215, 205, 255)));
            }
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
            fetch_realms,
            generate_realms,
            update_realms,
            edit_realms,
            undo_realms,
            redo_realms,
            cancel_realms,
            run_simulation,
            set_planet_params,
            inspect_point,
            apply_brush,
            undo_terrain,
            redo_terrain,
            preview_terrain,
            preview_layout,
            create_world,
            cancel_create_world,
            preview_plates,
            rebuild_plates,
            create_region,
            open_region,
            update_region,
            rename_region,
            delete_region,
            export_region_file,
            cancel_create_region,
            fetch_region_layer,
            region_frame_from_focus,
            fetch_region_realms,
            generate_region_realms,
            update_region_realms,
            edit_region_realms,
            undo_region_realms,
            redo_region_realms,
            fetch_region_cover,
            fetch_region_rivers,
            inspect_region_point,
            import_heightmap,
            rename_world,
            set_bookmarks,
            save_project_path,
            load_project_path,
            take_launch_open_path,
            export_file,
            run_global_erosion,
        ])
        .build(tauri::generate_context!())
        .expect("error while building AetherMaps desktop shell");

    app.run(|app_handle, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = event
            && let Some(path) = urls.into_iter().find_map(|url| url.to_file_path().ok())
        {
            queue_or_emit_open_file(app_handle, &path);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (app_handle, event);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_errors_serialize_as_code_and_message() {
        let cancelled =
            serde_json::to_value(CommandError::from(EngineError::Cancelled)).expect("serializes");
        assert_eq!(
            cancelled,
            serde_json::json!({ "code": "cancelled", "message": "simulation cancelled" })
        );

        let bad = serde_json::to_value(CommandError::bad_request("nope")).expect("serializes");
        assert_eq!(
            bad,
            serde_json::json!({ "code": "bad_request", "message": "nope" })
        );
    }

    #[test]
    fn unknown_layer_names_surface_a_typed_code() {
        let err = CommandError::from(LayerId::from_str("bogus").expect_err("unknown layer"));
        let value = serde_json::to_value(err).expect("serializes");
        assert_eq!(value["code"], "unknown_layer");
    }

    #[test]
    fn extract_aether_path_ignores_argv0_flags_and_other_extensions() {
        let args = vec![
            "aether-desktop".to_string(),
            "--some-flag".to_string(),
            "/tmp/notes.txt".to_string(),
            "/tmp/world.AETHER".to_string(),
            "/tmp/second.aether".to_string(),
        ];
        assert_eq!(
            extract_aether_path_from_args(args),
            Some(PathBuf::from("/tmp/world.AETHER"))
        );
        assert_eq!(
            extract_aether_path_from_args(["aether-desktop".to_string()]),
            None
        );
    }
}
