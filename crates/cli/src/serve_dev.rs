//! Local binary HTTP dev bridge (`aether-cli serve-dev`) exposing the real Rust [`WorldState`]
//! for browser development and headless Playwright visual verification.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use aether_engine::realms::{
    RealmEdit, RealmSettings, RegionFocus, RegionalEdit, RegionalRealmSettings,
};
use aether_engine::{
    BrushStroke, CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, CODE_BAD_REQUEST,
    CODE_INTERNAL, CODE_NOT_FOUND, DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH, EngineError,
    ErrorPayload, ExportRequest, GlobalErosionConfig, HeightmapImportConfig, LayerId,
    LayoutPreviewRequest, NewWorldSpec, NoopObserver, PlanetParams, PlateEditRequest,
    PlatePreviewRequest, RegionSpec, SimConfig, SyntheticWorldKind, TerrainPreviewRequest,
    ViewportBookmark, WorldSession, WorldState, generate_layout_preview_wire,
    generate_terrain_preview_wire, sanitize_filename,
};
use anyhow::{Context, Result, anyhow};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use tiny_http::{Header, Method, Request, Response, ResponseBox, Server, StatusCode};

use crate::fixtures::EarthFixtures;

/// Default localhost port for `aether-cli serve-dev`.
const DEFAULT_DEV_PORT: u16 = 41731;
/// Hard cap (`128 MiB`) on binary HTTP upload bodies (`.aether` archives / PNG heightmaps).
const MAX_UPLOAD_BYTES: usize = 128 * 1024 * 1024;
/// Monotonic counter for unique temporary download filenames.
static TEMP_DOWNLOAD_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Initial world loaded by `aether-cli serve-dev`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum DevWorldPreset {
    /// North-south mountain cordillera fantasy world (default).
    Cordillera,
    /// Pangea-like supercontinent fantasy world.
    Supercontinent,
    /// Equatorial volcanic archipelago fantasy world.
    Archipelago,
    /// Random procedural FBM + ridged world.
    Procedural,
    /// Real Earth reference elevation fixture (`512×256`).
    Earth,
}

/// Configuration for `aether-cli serve-dev`.
#[derive(Debug, Clone, Args)]
pub(crate) struct ServeDevConfig {
    /// Bind host address.
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    /// Bind TCP port.
    #[arg(long, default_value_t = DEFAULT_DEV_PORT)]
    pub port: u16,
    /// Initial world preset to load.
    #[arg(long, value_enum, default_value_t = DevWorldPreset::Cordillera)]
    pub world: DevWorldPreset,
    /// Directory containing Earth reference fixtures (used when `--world earth`).
    #[arg(long = "fixtures", default_value = "fixtures")]
    pub fixtures_dir: PathBuf,
    /// Edit grid width for procedural/synthetic startup worlds.
    #[arg(long, default_value_t = DEFAULT_EDIT_WIDTH)]
    pub edit_width: usize,
    /// Edit grid height for procedural/synthetic startup worlds.
    #[arg(long, default_value_t = DEFAULT_EDIT_HEIGHT)]
    pub edit_height: usize,
    /// Optional deterministic seed override for startup terrain generation.
    #[arg(long)]
    pub seed: Option<u64>,
    /// Run climate & hydrology simulation once before accepting requests.
    #[arg(long, default_value_t = false)]
    pub pre_simulate: bool,
}

#[derive(Debug, Serialize)]
struct HealthResponse<'a> {
    status: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    /// Human-readable message (kept as `error` for existing clients).
    error: String,
    /// Stable machine-readable code; clients branch on this, never on `error`.
    code: &'static str,
    /// Position of the plate edit at fault in the list that was sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    edit_index: Option<usize>,
}

impl From<ErrorPayload> for ErrorBody {
    fn from(payload: ErrorPayload) -> Self {
        Self {
            error: payload.message,
            code: payload.code,
            edit_index: payload.edit_index,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GenerateRealmsRequest {
    /// Defaults of the engine if missing.
    settings: Option<RealmSettings>,
}

#[derive(Debug, Deserialize)]
struct ParamsRequest {
    params: PlanetParams,
    sim_width: Option<usize>,
    sim_height: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct RenameWorldRequest {
    name: String,
}

#[derive(Debug, Deserialize)]
struct SetBookmarksRequest {
    bookmarks: Vec<ViewportBookmark>,
}

/// One NDJSON line of a run that reports progress `P` and ends with a result `R`.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StreamLine<P, R> {
    Progress {
        progress: P,
    },
    Complete {
        /// The result under the field name that the endpoint gives it.
        #[serde(flatten)]
        result: BTreeMap<&'static str, R>,
    },
    Error(ErrorBody),
}

/// Handler failure mapped onto an HTTP status + JSON `{error, code}` body.
#[derive(Debug)]
enum HttpError {
    BadRequest(String),
    NotFound(String),
    Internal(String),
    Engine(EngineError),
}

impl From<EngineError> for HttpError {
    fn from(err: EngineError) -> Self {
        Self::Engine(err)
    }
}

type HandlerResult = std::result::Result<ResponseBox, HttpError>;

/// Streams a temporary download file and removes it once the response body is dropped.
struct TempDownload {
    file: File,
    path: PathBuf,
}

impl Read for TempDownload {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Drop for TempDownload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Builds the startup [`WorldState`] for `preset` (shared by `serve-dev` and `aether-cli export`).
pub(crate) fn build_initial_world(
    preset: DevWorldPreset,
    edit_width: usize,
    edit_height: usize,
    seed: Option<u64>,
    fixtures_dir: &Path,
) -> Result<WorldState> {
    let world = match preset {
        DevWorldPreset::Cordillera => WorldState::new_synthetic(
            SyntheticWorldKind::Cordillera,
            edit_width,
            edit_height,
            seed,
        )?,
        DevWorldPreset::Supercontinent => WorldState::new_synthetic(
            SyntheticWorldKind::Supercontinent,
            edit_width,
            edit_height,
            seed,
        )?,
        DevWorldPreset::Archipelago => WorldState::new_synthetic(
            SyntheticWorldKind::Archipelago,
            edit_width,
            edit_height,
            seed,
        )?,
        DevWorldPreset::Procedural => WorldState::new_procedural(
            "Procedural World",
            edit_width,
            edit_height,
            seed.unwrap_or(42_001),
        )?,
        DevWorldPreset::Earth => {
            let fixtures = EarthFixtures::load(fixtures_dir)?;
            WorldState::from_elevation("Earth Reference", fixtures.elevation)
        }
    };
    Ok(world)
}

/// Starts the blocking HTTP dev server until interrupted.
pub(crate) fn run_serve_dev(cfg: &ServeDevConfig) -> Result<()> {
    let mut world = build_initial_world(
        cfg.world,
        cfg.edit_width,
        cfg.edit_height,
        cfg.seed,
        &cfg.fixtures_dir,
    )?;
    if cfg.pre_simulate {
        world.run_simulation(PlanetParams::default(), None, &mut NoopObserver)?;
    }
    let meta = world.meta();
    let bind_addr = format!("{}:{}", cfg.host, cfg.port);
    let server = Server::http(&bind_addr)
        .map_err(|err| anyhow!("failed to bind dev server on {bind_addr}: {err}"))?;

    println!(
        "aether-cli serve-dev listening on http://{bind_addr} | world={} ({}x{}, sim={}x{}, simulated={})",
        meta.name,
        meta.edit_width,
        meta.edit_height,
        meta.sim_width,
        meta.sim_height,
        meta.has_simulation
    );

    let shared = Arc::new(WorldSession::new(world));

    for request in server.incoming_requests() {
        let session = Arc::clone(&shared);
        thread::spawn(move || {
            handle_request(request, &session);
        });
    }

    Ok(())
}

fn handle_request(mut request: Request, session: &Arc<WorldSession>) {
    let method = request.method().clone();
    let url = request.url().to_string();
    let (path, query) = split_url(&url);

    // Streamed endpoints write directly to the socket so each progress line flushes immediately.
    if method == Method::Post && path == "/api/world/simulate" {
        handle_simulate(request, session);
        return;
    }
    if method == Method::Post && path == "/api/world/erode" {
        handle_erode(request, session);
        return;
    }

    if method == Method::Post && path == "/api/world/new" {
        handle_create_world(request, session);
        return;
    }
    if method == Method::Post && path == "/api/world/plates/rebuild" {
        handle_rebuild_plates(request, session);
        return;
    }

    if method == Method::Post && path == "/api/world/realms/generate" {
        handle_generate_realms(request, session);
        return;
    }
    if method == Method::Post && path == "/api/world/realms/update" {
        stream_run(request, "meta", |on_progress| {
            session.update_realms(on_progress)
        });
        return;
    }
    if method == Method::Post && path == "/api/world/realms/edit" {
        handle_edit_realms(request, session);
        return;
    }
    if method == Method::Post && path == "/api/region/new" {
        handle_create_region(request, session);
        return;
    }
    if method == Method::Post && path == "/api/region/update" {
        handle_update_region(request, session);
        return;
    }

    let result = if method == Method::Options {
        Ok(Response::empty(StatusCode(204)).boxed())
    } else {
        route(&mut request, &method, path, query, session)
    };
    let resp = result.unwrap_or_else(|err| error_response(&err));
    respond(request, resp);
}

fn respond(request: Request, mut resp: ResponseBox) {
    add_cors_headers(&mut resp);
    let _ = request.respond(resp);
}

fn route(
    request: &mut Request,
    method: &Method,
    path: &str,
    query: Option<&str>,
    session: &Arc<WorldSession>,
) -> HandlerResult {
    match (method, path) {
        (Method::Get, "/api/health") => Ok(json_response(
            200,
            &HealthResponse {
                status: "ok",
                engine_id: CLIMATE_ENGINE_25D_ID,
                engine_version: CLIMATE_ENGINE_25D_VERSION,
            },
        )),
        (Method::Get, "/api/world/meta") => {
            Ok(json_response(200, &session.with_world(|w| Ok(w.meta()))?))
        }
        (Method::Get, "/api/world/inspect") => {
            let lat = parse_required_query::<f64>(query, "lat")?;
            let lon = parse_required_query::<f64>(query, "lon")?;
            Ok(json_response(
                200,
                &session.with_world(|w| w.inspect_point(lat, lon))?,
            ))
        }
        (Method::Get, "/api/world/rivers") => {
            let min_q = parse_optional_query::<f32>(query, "min_discharge_m3ps")?;
            Ok(json_response(
                200,
                &session.with_world(|w| w.river_network(min_q))?,
            ))
        }
        (_, p) if p.starts_with("/api/world/realms") => {
            route_realms(method, &p["/api/world/realms".len()..], session)
        }
        (Method::Get, p) if p.starts_with("/api/world/layer/") => {
            handle_layer(&p["/api/world/layer/".len()..], query, session)
        }
        (_, p) if p.starts_with("/api/region/") => {
            route_region(request, method, &p["/api/region/".len()..], query, session)
        }
        (Method::Post, "/api/world/params") => {
            let req: ParamsRequest = read_json_body(request)?;
            let sim_config = SimConfig::from_optional(req.sim_width, req.sim_height)?;
            Ok(json_response(
                200,
                &session.with_world(|w| w.set_planet_params(req.params, sim_config))?,
            ))
        }
        (Method::Post, "/api/world/brush") => {
            let stroke: BrushStroke = read_json_body(request)?;
            Ok(binary_octet_response(
                session.mutate_terrain(|w| w.apply_brush_wire_bytes(stroke))?,
            ))
        }
        (Method::Post, "/api/world/undo" | "/api/world/redo") => {
            handle_undo_redo(path.ends_with("redo"), session)
        }
        (Method::Post, "/api/world/preview") => {
            let req: TerrainPreviewRequest = read_json_body(request)?;
            Ok(binary_octet_response(generate_terrain_preview_wire(&req)?))
        }
        (Method::Post, "/api/world/preview-layout") => {
            let req: LayoutPreviewRequest = read_json_body(request)?;
            Ok(binary_octet_response(generate_layout_preview_wire(&req)?))
        }
        (Method::Post, "/api/world/plates/preview") => {
            let req: PlatePreviewRequest = read_json_body(request)?;
            Ok(binary_octet_response(session.preview_plates(&req)?))
        }
        (Method::Post, "/api/world/new/cancel") => {
            session.cancel_world_build();
            Ok(Response::empty(StatusCode(204)).boxed())
        }
        (Method::Post, "/api/world/import-heightmap") => {
            handle_import_heightmap(request, query, session)
        }
        (Method::Post, "/api/world/rename") => {
            let body: RenameWorldRequest = read_json_body(request)?;
            Ok(json_response(
                200,
                &session.with_world(|w| Ok(w.rename_world(body.name)))?,
            ))
        }
        (Method::Post, "/api/world/bookmarks") => {
            let body: SetBookmarksRequest = read_json_body(request)?;
            Ok(json_response(
                200,
                &session.with_world(|w| w.set_bookmarks(body.bookmarks))?,
            ))
        }
        (Method::Get, "/api/world/project/save") => handle_project_save(session),
        (Method::Post, "/api/world/project/load") => {
            let bytes = read_binary_body(request, MAX_UPLOAD_BYTES)?;
            Ok(json_response(
                200,
                &session.replace_world(|w| w.load_project_bytes(&bytes))?,
            ))
        }
        (Method::Post, "/api/world/export-download") => handle_export_download(request, session),
        _ => Err(HttpError::NotFound(format!("route not found: {path}"))),
    }
}

/// Endpoints of the political map.
fn route_realms(method: &Method, path: &str, session: &WorldSession) -> HandlerResult {
    match (method, path) {
        (Method::Get, "") => Ok(binary_octet_response(
            session.with_world(|w| w.realms_wire_bytes())?,
        )),
        (Method::Post, "/undo") => Ok(json_response(200, &session.undo_realms()?)),
        (Method::Post, "/redo") => Ok(json_response(200, &session.redo_realms()?)),
        (Method::Post, "/cancel") => {
            session.cancel_realms();
            Ok(json_response(200, &serde_json::json!({})))
        }
        _ => Err(HttpError::NotFound(format!(
            "route not found: /api/world/realms{path}"
        ))),
    }
}

/// Endpoints of the open regional map.
fn route_region(
    request: &mut Request,
    method: &Method,
    path: &str,
    query: Option<&str>,
    session: &WorldSession,
) -> HandlerResult {
    match (method, path) {
        (Method::Get, "inspect") => {
            let lat = parse_required_query::<f64>(query, "lat")?;
            let lon = parse_required_query::<f64>(query, "lon")?;
            let report = session.with_region(|r| r.inspect_point(lat, lon))?;
            Ok(json_response(200, &report))
        }
        (Method::Get, "cover") => Ok(binary_octet_response(
            session.with_region(|r| Ok(r.cover_wire_bytes()))?,
        )),
        (Method::Get, "rivers") => Ok(binary_octet_response(
            session.with_region(|r| Ok(r.rivers_wire_bytes()))?,
        )),
        (Method::Get, p) if p.starts_with("layer/") => {
            let layer = LayerId::from_str(&p["layer/".len()..])?;
            let month = parse_optional_query::<usize>(query, "month")?;
            Ok(binary_octet_response(
                session.region_layer_wire_bytes(layer, month)?,
            ))
        }
        (Method::Post, "frame-from-focus") => {
            let body: RegionFocusRequest = read_json_body(request)?;
            Ok(json_response(200, &session.frame_for_focus(body.focus)?))
        }
        (Method::Get, "realms") => Ok(json_response(200, &session.region_realms_view()?)),
        (Method::Post, "realms/generate") => {
            let body: GenerateRegionRealmsRequest = read_json_body(request)?;
            Ok(json_response(
                200,
                &session.generate_region_realms(body.settings.unwrap_or_default())?,
            ))
        }
        (Method::Post, "realms/update") => Ok(json_response(200, &session.update_region_realms()?)),
        (Method::Post, "realms/edit") => {
            let edit: RegionalEdit = read_json_body(request)?;
            Ok(json_response(200, &session.edit_region_realms(edit)?))
        }
        (Method::Post, "realms/undo") => Ok(json_response(200, &session.undo_region_realms()?)),
        (Method::Post, "realms/redo") => Ok(json_response(200, &session.redo_region_realms()?)),
        (Method::Post, "open") => {
            let body: RegionIdRequest = read_json_body(request)?;
            Ok(json_response(200, &session.open_region(&body.id)?))
        }
        (Method::Post, "rename") => {
            let body: RenameRegionRequest = read_json_body(request)?;
            Ok(json_response(
                200,
                &session.rename_region(&body.id, &body.name)?,
            ))
        }
        (Method::Post, "delete") => {
            let body: RegionIdRequest = read_json_body(request)?;
            Ok(json_response(200, &session.delete_region(&body.id)?))
        }
        (Method::Post, "export-download") => handle_region_export_download(request, session),
        (Method::Post, "new/cancel") => {
            session.cancel_region();
            Ok(Response::empty(StatusCode(204)).boxed())
        }
        _ => Err(HttpError::NotFound(format!(
            "route not found: /api/region/{path}"
        ))),
    }
}

fn handle_undo_redo(redo: bool, session: &WorldSession) -> HandlerResult {
    let wire = session.mutate_terrain(|w| {
        Ok(if redo {
            w.redo_wire_bytes()
        } else {
            w.undo_wire_bytes()
        })
    })?;
    Ok(wire.map_or_else(
        || Response::empty(StatusCode(204)).boxed(),
        binary_octet_response,
    ))
}

fn handle_import_heightmap(
    request: &mut Request,
    query: Option<&str>,
    session: &WorldSession,
) -> HandlerResult {
    let raw_cfg = query_param(query, "config")
        .ok_or_else(|| bad_request("missing `config` query parameter"))?;
    let cfg: HeightmapImportConfig = serde_json::from_str(&percent_decode_simple(raw_cfg))
        .map_err(|err| bad_request(format!("invalid heightmap import config: {err}")))?;
    let png_bytes = read_binary_body(request, MAX_UPLOAD_BYTES)?;
    Ok(json_response(
        200,
        &session.replace_world(|w| w.import_heightmap(&png_bytes, &cfg))?,
    ))
}

fn handle_project_save(session: &WorldSession) -> HandlerResult {
    let (filename, bytes) = session.with_world(|w| {
        let filename = format!("{}.aether", sanitize_filename(w.name()));
        w.save_project_bytes().map(|bytes| (filename, bytes))
    })?;
    let mut resp = Response::from_data(bytes).boxed();
    push_header(&mut resp, "Content-Type", "application/octet-stream");
    push_header(&mut resp, "X-Aether-Filename", &filename);
    push_header(&mut resp, "Cache-Control", "no-store");
    Ok(resp)
}

fn handle_layer(layer_name: &str, query: Option<&str>, session: &WorldSession) -> HandlerResult {
    let layer = LayerId::from_str(layer_name)?;
    let month = parse_optional_query::<usize>(query, "month")?;
    let wire = session.with_world(|w| w.layer_wire_bytes(layer, month))?;

    // Dimensions travel in the body header (same frame as the Tauri bridge).
    Ok(binary_octet_response(wire))
}

/// Streams the progress of `run`, then its result as field `result_name`.
fn stream_run<P: Serialize, R: Serialize>(
    request: Request,
    result_name: &'static str,
    run: impl FnOnce(&mut dyn FnMut(P)) -> Result<R, EngineError>,
) {
    // Write errors mean the client went away; the run still completes and updates the session.
    let mut writer = request.into_writer();
    let _ = write_stream_head(&mut writer);
    let result = run(&mut |progress| {
        let _ = write_stream_line(&mut writer, &StreamLine::<P, R>::Progress { progress });
    });
    let last = match result {
        Ok(result) => StreamLine::<P, R>::Complete {
            result: BTreeMap::from([(result_name, result)]),
        },
        Err(err) => StreamLine::Error(ErrorPayload::from(err).into()),
    };
    let _ = write_stream_line(&mut writer, &last);
    let _ = write_stream_end(&mut writer);
}

fn handle_simulate(mut request: Request, session: &WorldSession) {
    let parsed = read_json_body::<ParamsRequest>(&mut request).and_then(|req| {
        let sim_config = SimConfig::from_optional(req.sim_width, req.sim_height)?;
        Ok((req.params, sim_config))
    });
    match parsed {
        Ok((params, sim_config)) => stream_run(request, "summary", |on_progress| {
            session.run_simulation(params, sim_config, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

fn handle_create_world(mut request: Request, session: &WorldSession) {
    match read_json_body::<NewWorldSpec>(&mut request) {
        Ok(spec) => stream_run(request, "meta", |on_progress| {
            session.create_world(&spec, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

/// Rebuilds the terrain from edited plates, streaming progress like [`handle_create_world`].
fn handle_rebuild_plates(mut request: Request, session: &WorldSession) {
    match read_json_body::<PlateEditRequest>(&mut request) {
        Ok(edits) => stream_run(request, "meta", |on_progress| {
            session.rebuild_plates(&edits, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

#[derive(Deserialize)]
struct RegionFocusRequest {
    focus: RegionFocus,
}

#[derive(Default, Deserialize)]
struct GenerateRegionRealmsRequest {
    #[serde(default)]
    settings: Option<RegionalRealmSettings>,
}

#[derive(Deserialize)]
struct RegionIdRequest {
    id: String,
}

#[derive(Deserialize)]
struct RenameRegionRequest {
    id: String,
    name: String,
}

/// Makes a political map, streaming progress like [`handle_create_world`].
fn handle_generate_realms(mut request: Request, session: &WorldSession) {
    match read_json_body::<GenerateRealmsRequest>(&mut request) {
        Ok(body) => stream_run(request, "meta", |on_progress| {
            session.generate_realms(body.settings.unwrap_or_default(), None, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

/// Applies an edit to the political map, streaming progress like [`handle_create_world`].
fn handle_edit_realms(mut request: Request, session: &WorldSession) {
    match read_json_body::<RealmEdit>(&mut request) {
        Ok(edit) => stream_run(request, "meta", |on_progress| {
            session.edit_realms(&edit, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

/// Makes a regional map, streaming progress like [`handle_create_world`].
fn handle_create_region(mut request: Request, session: &WorldSession) {
    match read_json_body::<RegionSpec>(&mut request) {
        Ok(spec) => stream_run(request, "meta", |on_progress| {
            session.create_region(spec, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

/// Rebuilds an existing saved region from the current simulation, streaming progress.
fn handle_update_region(mut request: Request, session: &WorldSession) {
    match read_json_body::<RegionIdRequest>(&mut request) {
        Ok(body) => stream_run(request, "meta", |on_progress| {
            session.update_region(&body.id, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

fn handle_erode(mut request: Request, session: &WorldSession) {
    match read_json_body::<GlobalErosionConfig>(&mut request) {
        Ok(config) => stream_run(request, "result", |on_progress| {
            session.run_global_erosion(config, on_progress)
        }),
        Err(err) => respond(request, error_response(&err)),
    }
}

/// Writes the status line and headers of a chunked NDJSON response.
///
/// `tiny_http` buffers chunked bodies until `8 KiB` have accumulated, which would deliver every
/// progress line at once when the run ends.
fn write_stream_head(writer: &mut impl Write) -> io::Result<()> {
    write!(writer, "HTTP/1.1 200 OK\r\n")?;
    write!(writer, "Content-Type: application/x-ndjson\r\n")?;
    write!(writer, "Cache-Control: no-store\r\n")?;
    write!(writer, "Transfer-Encoding: chunked\r\n")?;
    write!(writer, "Connection: close\r\n")?;
    for (name, value) in CORS_HEADERS {
        write!(writer, "{name}: {value}\r\n")?;
    }
    write!(writer, "\r\n")?;
    writer.flush()
}

/// Writes one NDJSON line as its own HTTP chunk and flushes it.
fn write_stream_line<T: Serialize>(writer: &mut impl Write, line: &T) -> Result<()> {
    let mut bytes = serde_json::to_vec(line).context("serializing stream line")?;
    bytes.push(b'\n');
    write!(writer, "{:x}\r\n", bytes.len())?;
    writer.write_all(&bytes)?;
    writer.write_all(b"\r\n")?;
    writer.flush()?;
    Ok(())
}

/// Writes the terminating zero-length chunk.
fn write_stream_end(writer: &mut impl Write) -> io::Result<()> {
    writer.write_all(b"0\r\n\r\n")?;
    writer.flush()
}

fn binary_octet_response(bytes: Vec<u8>) -> ResponseBox {
    let mut resp = Response::from_data(bytes).boxed();
    push_header(&mut resp, "Content-Type", "application/octet-stream");
    push_header(&mut resp, "Cache-Control", "no-store");
    resp
}

fn handle_export_download(request: &mut Request, session: &WorldSession) -> HandlerResult {
    stream_export_download(request, |req, path| {
        session.with_world(|w| w.export_download_to_file(req, path))
    })
}

fn handle_region_export_download(request: &mut Request, session: &WorldSession) -> HandlerResult {
    stream_export_download(request, |req, path| {
        session.with_region(|r| r.export_download_to_file(req, path))
    })
}

fn stream_export_download(
    request: &mut Request,
    export: impl FnOnce(&ExportRequest, &Path) -> Result<(String, &'static str), EngineError>,
) -> HandlerResult {
    let req: ExportRequest = read_json_body(request)?;

    let seq = TEMP_DOWNLOAD_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("aether_export_{}_{seq}.tmp", std::process::id()));
    let result = export(&req, &path)
        .map_err(HttpError::from)
        .and_then(|meta| {
            let file = File::open(&path).map_err(|_| {
                HttpError::Internal("failed to open generated export artifact".to_string())
            })?;
            Ok((meta, file))
        });
    let ((filename, content_type), file) = match result {
        Ok(ok) => ok,
        Err(err) => {
            let _ = fs::remove_file(&path);
            return Err(err);
        }
    };

    let len = file
        .metadata()
        .ok()
        .and_then(|m| usize::try_from(m.len()).ok());
    // `TempDownload` deletes the file once tiny_http has finished streaming the body.
    let body = TempDownload { file, path };
    let mut resp = Response::new(StatusCode(200), Vec::new(), body, len, None).boxed();
    push_header(&mut resp, "Content-Type", content_type);
    push_header(&mut resp, "X-Aether-Filename", &filename);
    push_header(&mut resp, "Cache-Control", "no-store");
    Ok(resp)
}

fn bad_request(msg: impl Into<String>) -> HttpError {
    HttpError::BadRequest(msg.into())
}

fn read_binary_body(
    request: &mut Request,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, HttpError> {
    let too_large = || bad_request(format!("request body exceeds {max_bytes} byte limit"));
    let hint = request.body_length().unwrap_or(0);
    if hint > max_bytes {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(hint);
    let mut limited = request.as_reader().take((max_bytes as u64) + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|err| bad_request(format!("failed to read binary body: {err}")))?;
    if bytes.len() > max_bytes {
        return Err(too_large());
    }
    Ok(bytes)
}

fn read_json_body<T: for<'de> Deserialize<'de>>(
    request: &mut Request,
) -> std::result::Result<T, HttpError> {
    const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
    let bytes = read_binary_body(request, MAX_JSON_BYTES)?;
    serde_json::from_slice(&bytes).map_err(|err| bad_request(format!("invalid JSON body: {err}")))
}

fn split_url(url: &str) -> (&str, Option<&str>) {
    match url.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (url, None),
    }
}

fn query_param<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    query?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
}

fn parse_query_value<T: FromStr>(key: &str, raw: &str) -> std::result::Result<T, HttpError> {
    raw.parse::<T>()
        .map_err(|_| bad_request(format!("invalid query parameter `{key}`: `{raw}`")))
}

fn parse_optional_query<T: FromStr>(
    query: Option<&str>,
    key: &str,
) -> std::result::Result<Option<T>, HttpError> {
    match query_param(query, key) {
        None | Some("") => Ok(None),
        Some(raw) => parse_query_value(key, raw).map(Some),
    }
}

fn parse_required_query<T: FromStr>(
    query: Option<&str>,
    key: &str,
) -> std::result::Result<T, HttpError> {
    let raw = query_param(query, key)
        .ok_or_else(|| bad_request(format!("missing required query parameter `{key}`")))?;
    parse_query_value(key, raw)
}

fn percent_decode_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn json_response<T: Serialize>(status: u16, value: &T) -> ResponseBox {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::from_data(body)
        .with_status_code(StatusCode(status))
        .boxed();
    push_header(&mut resp, "Content-Type", "application/json");
    push_header(&mut resp, "Cache-Control", "no-store");
    resp
}

const fn engine_error_status(err: &EngineError) -> u16 {
    match err {
        EngineError::RejectedEdit { source, .. } => engine_error_status(source),
        EngineError::SimulationRequired
        | EngineError::SimulationOutdated
        | EngineError::NoRegion
        | EngineError::NoRealms
        | EngineError::NoPlates => 409,
        EngineError::UnknownLayer { .. } | EngineError::RegionNotFound { .. } => 404,
        EngineError::NotImplemented { .. } => 501,
        EngineError::Cancelled => 499,
        EngineError::InvalidDimensions { .. }
        | EngineError::BufferLengthMismatch { .. }
        | EngineError::InvalidParameter { .. }
        | EngineError::NonFiniteValue { .. }
        | EngineError::GridDimensionMismatch { .. }
        | EngineError::InvalidImage { .. }
        | EngineError::InvalidProject { .. }
        | EngineError::InvalidPlates { .. }
        | EngineError::InvalidRealmEdit { .. }
        | EngineError::ExportFailed { .. } => 400,
        EngineError::SolverNotConverged { .. } | EngineError::SessionPoisoned => 500,
    }
}

fn error_response(err: &HttpError) -> ResponseBox {
    let (status, payload) = match err {
        HttpError::BadRequest(msg) => (400, ErrorPayload::new(CODE_BAD_REQUEST, msg)),
        HttpError::NotFound(msg) => (404, ErrorPayload::new(CODE_NOT_FOUND, msg)),
        HttpError::Internal(msg) => (500, ErrorPayload::new(CODE_INTERNAL, msg)),
        HttpError::Engine(err) => (engine_error_status(err), err.into()),
    };
    json_response(status, &ErrorBody::from(payload))
}

const CORS_HEADERS: [(&str, &str); 4] = [
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, POST, OPTIONS"),
    ("Access-Control-Allow-Headers", "Content-Type"),
    ("Access-Control-Expose-Headers", "X-Aether-Filename"),
];

fn add_cors_headers(resp: &mut ResponseBox) {
    for (name, value) in CORS_HEADERS {
        push_header(resp, name, value);
    }
}

fn push_header(resp: &mut ResponseBox, name: &str, value: &str) {
    if let Ok(header) = Header::from_bytes(name.as_bytes(), value.as_bytes()) {
        resp.add_header(header);
    }
}

#[cfg(test)]
mod tests {
    use aether_engine::LAYER_WIRE_HEADER_BYTES;

    use super::*;

    /// Records the bytes delivered by each `flush`.
    #[derive(Default)]
    struct FlushRecorder {
        pending: Vec<u8>,
        flushed: Vec<Vec<u8>>,
    }

    impl Write for FlushRecorder {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.pending.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed.push(std::mem::take(&mut self.pending));
            Ok(())
        }
    }

    /// Strips the HTTP chunk framing, checking the declared length.
    fn chunk_body(chunk: &[u8]) -> String {
        let text = std::str::from_utf8(chunk).expect("utf-8 chunk");
        let (size, rest) = text.split_once("\r\n").expect("chunk size line");
        let body = rest.strip_suffix("\r\n").expect("chunk terminator");
        assert_eq!(
            usize::from_str_radix(size, 16).expect("hex size"),
            body.len()
        );
        body.to_string()
    }

    #[test]
    fn query_and_config_parsing_behave_as_expected() {
        assert_eq!(split_url("/api/world/meta"), ("/api/world/meta", None));
        assert_eq!(
            split_url("/api/world/layer/temperature?month=6"),
            ("/api/world/layer/temperature", Some("month=6"))
        );
        assert_eq!(
            parse_optional_query::<usize>(Some("month=6"), "month").expect("valid month"),
            Some(6)
        );
        assert_eq!(
            parse_optional_query::<usize>(None, "month").expect("missing month is None"),
            None
        );
        assert!(parse_optional_query::<usize>(Some("month=abc"), "month").is_err());
        assert!(
            parse_optional_query::<f32>(Some("min_discharge_m3ps=bogus"), "min_discharge_m3ps")
                .is_err()
        );
        assert!(
            (parse_required_query::<f64>(Some("lat=-12.5&lon=42.0"), "lat").expect("lat") + 12.5)
                .abs()
                < 1e-12
        );
        assert!(
            (parse_required_query::<f64>(Some("lat=-12.5&lon=42.0"), "lon").expect("lon") - 42.0)
                .abs()
                < 1e-12
        );
        assert!(parse_required_query::<f64>(Some("lat=10"), "lon").is_err());

        let cfg_json = r#"{"name":"Terre%20M%C3%A9diane","target_width":64,"target_height":32,"min_elevation_m":-5000,"max_elevation_m":6000,"sea_level_norm":0.45,"auto_bathymetry":true}"#;
        let cfg: HeightmapImportConfig =
            serde_json::from_str(&percent_decode_simple(cfg_json)).expect("import config");
        assert_eq!(cfg.name, "Terre Médiane");
        assert_eq!(cfg.target_width, 64);
    }

    #[test]
    fn build_initial_world_and_stream_simulation_lines_work() {
        let world = build_initial_world(
            DevWorldPreset::Cordillera,
            32,
            16,
            Some(123),
            Path::new("fixtures"),
        )
        .expect("initial world builds");
        let session = WorldSession::new(world);
        assert!(
            !session
                .with_world(|w| Ok(w.meta().has_simulation))
                .expect("meta")
        );

        let elev = session
            .with_world(|w| w.layer_wire_bytes(LayerId::Elevation, None))
            .expect("elevation binary");
        assert_eq!(elev.len(), LAYER_WIRE_HEADER_BYTES + 32 * 16 * 4);
        assert!(matches!(
            session.with_world(|w| w.layer_wire_bytes(LayerId::Biome, None)),
            Err(EngineError::SimulationRequired)
        ));

        let mut wire = FlushRecorder::default();
        let summary = session
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                |progress| {
                    write_stream_line(&mut wire, &StreamLine::<_, ()>::Progress { progress })
                        .expect("progress");
                },
            )
            .expect("simulation succeeds");
        let complete = StreamLine::<(), _>::Complete {
            result: BTreeMap::from([("summary", summary)]),
        };
        write_stream_line(&mut wire, &complete).expect("write complete line");

        // Every line leaves as its own flushed chunk, so progress arrives while the run is live.
        let ndjson: String = wire.flushed.iter().map(|chunk| chunk_body(chunk)).collect();
        assert_eq!(wire.flushed.len(), ndjson.lines().count());
        let lines: Vec<serde_json::Value> = ndjson
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid ndjson line"))
            .collect();
        assert!(lines.iter().any(|v| v["type"] == "progress"));
        assert_eq!(
            lines.last().and_then(|v| v["type"].as_str()),
            Some("complete")
        );
        assert!(lines.last().is_some_and(|v| v["summary"].is_object()));

        let biome = session
            .with_world(|w| w.layer_wire_bytes(LayerId::Biome, None))
            .expect("biome available after sim");
        assert_eq!(biome.len(), LAYER_WIRE_HEADER_BYTES + 32 * 16);
    }

    #[test]
    fn error_bodies_carry_stable_codes() {
        fn body(err: &HttpError) -> (u16, serde_json::Value) {
            let resp = error_response(err);
            let status = resp.status_code().0;
            let mut raw = String::new();
            let mut reader = resp.into_reader();
            reader.read_to_string(&mut raw).expect("read body");
            (status, serde_json::from_str(&raw).expect("json body"))
        }

        let (status, v) = body(&HttpError::Engine(EngineError::SimulationRequired));
        assert_eq!(status, 409);
        assert_eq!(v["code"], "simulation_required");
        assert_eq!(v["error"], "climate simulation has not been run yet");

        let (status, v) = body(&HttpError::Engine(EngineError::Cancelled));
        assert_eq!((status, v["code"].as_str()), (499, Some("cancelled")));

        assert_eq!(v.get("edit_index"), None);

        let (status, v) = body(&HttpError::Engine(EngineError::RejectedEdit {
            index: 3,
            source: Box::new(EngineError::InvalidPlates { detail: "d".into() }),
        }));
        assert_eq!((status, v["code"].as_str()), (400, Some("invalid_plates")));
        assert_eq!(v["edit_index"], 3);

        let (status, v) = body(&bad_request("bad query"));
        assert_eq!((status, v["code"].as_str()), (400, Some("bad_request")));

        let (status, v) = body(&HttpError::NotFound("nope".into()));
        assert_eq!((status, v["code"].as_str()), (404, Some("not_found")));

        let (status, v) = body(&HttpError::Internal("boom".into()));
        assert_eq!((status, v["code"].as_str()), (500, Some("internal")));
    }

    #[test]
    fn stream_error_line_carries_code() {
        let mut wire = FlushRecorder::default();
        let err = EngineError::RejectedEdit {
            index: 2,
            source: Box::new(EngineError::Cancelled),
        };
        write_stream_line(
            &mut wire,
            &StreamLine::<(), ()>::Error(ErrorPayload::from(err).into()),
        )
        .expect("write");
        let raw = chunk_body(&wire.flushed[0]);
        let line: serde_json::Value = serde_json::from_str(raw.trim()).expect("json");
        assert_eq!(line["type"], "error");
        assert_eq!(line["code"], "cancelled");
        assert_eq!(line["error"], "simulation cancelled");
        assert_eq!(line["edit_index"], 2);
    }
}
