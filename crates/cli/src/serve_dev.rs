//! Local binary HTTP dev bridge (`aether-cli serve-dev`) exposing the real Rust [`WorldState`]
//! for browser development and headless Playwright visual verification.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use aether_engine::{
    BrushStroke, CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, DEFAULT_EDIT_HEIGHT,
    DEFAULT_EDIT_WIDTH, DirtyPatch, EngineError, ExportRequest, HeightmapImportConfig, LayerId,
    NewWorldSpec, NoopObserver, PlanetParams, SimConfig, SimObserver, SimProgress,
    SimProgressEvent, SimSummary, SyntheticWorldKind, ViewportBookmark, WorldState,
    execute_simulation, sanitize_filename,
};
use anyhow::{Context, Result, anyhow};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::fixtures::EarthFixtures;

/// Default localhost port for `aether-cli serve-dev`.
pub(crate) const DEFAULT_DEV_PORT: u16 = 41731;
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
    error: String,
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

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum SimStreamLine {
    Progress { progress: SimProgressEvent },
    Complete { summary: SimSummary },
    Error { error: String },
}

/// Shared runtime state backing the local HTTP dev server.
struct ServerState {
    world: Mutex<WorldState>,
    sim_generation: AtomicU64,
}

impl ServerState {
    fn bump_sim_generation(&self) -> u64 {
        self.sim_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn with_world<T>(&self, f: impl FnOnce(&mut WorldState) -> T) -> Result<T, &'static str> {
        let mut guard = self.world.lock().map_err(|_| "world state lock poisoned")?;
        Ok(f(&mut guard))
    }
}

/// Removes a temporary download file when dropped.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Builds the initial [`WorldState`] according to `cfg`.
pub(crate) fn build_initial_world(cfg: &ServeDevConfig) -> Result<WorldState> {
    let mut world = match cfg.world {
        DevWorldPreset::Cordillera => WorldState::new_synthetic(
            SyntheticWorldKind::Cordillera,
            cfg.edit_width,
            cfg.edit_height,
            cfg.seed,
        )?,
        DevWorldPreset::Supercontinent => WorldState::new_synthetic(
            SyntheticWorldKind::Supercontinent,
            cfg.edit_width,
            cfg.edit_height,
            cfg.seed,
        )?,
        DevWorldPreset::Archipelago => WorldState::new_synthetic(
            SyntheticWorldKind::Archipelago,
            cfg.edit_width,
            cfg.edit_height,
            cfg.seed,
        )?,
        DevWorldPreset::Procedural => WorldState::new_procedural(
            "Procedural World",
            cfg.edit_width,
            cfg.edit_height,
            cfg.seed.unwrap_or(42_001),
        )?,
        DevWorldPreset::Earth => {
            let fixtures = EarthFixtures::load(&cfg.fixtures_dir)?;
            WorldState::from_elevation("Earth Reference", fixtures.elevation)
        }
    };

    if cfg.pre_simulate {
        world.run_simulation(PlanetParams::default(), None, &mut NoopObserver)?;
    }

    Ok(world)
}

/// Starts the blocking HTTP dev server until interrupted.
pub(crate) fn run_serve_dev(cfg: &ServeDevConfig) -> Result<()> {
    let world = build_initial_world(cfg)?;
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

    let shared = Arc::new(ServerState {
        world: Mutex::new(world),
        sim_generation: AtomicU64::new(0),
    });

    for request in server.incoming_requests() {
        let state = Arc::clone(&shared);
        thread::spawn(move || {
            handle_request(request, &state);
        });
    }

    Ok(())
}

fn handle_request(request: Request, state: &Arc<ServerState>) {
    let method = request.method().clone();
    let url = request.url().to_string();
    let (path, query) = split_url(&url);

    if method == Method::Options {
        let mut resp = Response::empty(StatusCode(204));
        add_cors_headers(&mut resp);
        let _ = request.respond(resp);
        return;
    }

    match (method, path) {
        (Method::Get, "/api/health") => {
            respond_json(
                request,
                200,
                &HealthResponse {
                    status: "ok",
                    engine_id: CLIMATE_ENGINE_25D_ID,
                    engine_version: CLIMATE_ENGINE_25D_VERSION,
                },
            );
        }
        (Method::Get, "/api/world/meta") => match state.with_world(|w| w.meta()) {
            Ok(meta) => respond_json(request, 200, &meta),
            Err(msg) => respond_error(request, 500, msg),
        },
        (Method::Get, "/api/world/inspect") => handle_inspect(request, query, state),
        (Method::Get, "/api/world/rivers") => handle_rivers(request, query, state),
        (Method::Get, p) if p.starts_with("/api/world/layer/") => {
            let layer_name = &p["/api/world/layer/".len()..];
            handle_layer(request, layer_name, query, state);
        }
        (Method::Post, "/api/world/simulate") => handle_simulate(request, state),
        (Method::Post, "/api/world/params") => handle_set_planet_params(request, state),
        (Method::Post, "/api/world/brush") => handle_brush(request, state),
        (Method::Post, "/api/world/undo") => handle_undo_redo(request, state, false),
        (Method::Post, "/api/world/redo") => handle_undo_redo(request, state, true),
        (Method::Post, "/api/world/new") => {
            handle_json_engine_post(request, state, true, |world, spec: NewWorldSpec| {
                world.create_world(&spec)
            });
        }
        (Method::Post, "/api/world/import-heightmap") => {
            handle_import_heightmap(request, query, state);
        }
        (Method::Post, "/api/world/rename") => {
            handle_json_engine_post(request, state, false, |world, body: RenameWorldRequest| {
                Ok(world.rename_world(body.name))
            });
        }
        (Method::Post, "/api/world/bookmarks") => {
            handle_json_engine_post(request, state, false, |world, body: SetBookmarksRequest| {
                world.set_bookmarks(body.bookmarks)
            });
        }
        (Method::Get, "/api/world/project/save") => handle_save_project(request, state),
        (Method::Post, "/api/world/project/load") => handle_load_project(request, state),
        (Method::Post, "/api/world/export") => {
            handle_json_engine_post(request, state, false, |world, req: ExportRequest| {
                world.export_file(&req)
            });
        }
        (Method::Post, "/api/world/export-download") => handle_export_download(request, state),
        _ => respond_error(request, 404, &format!("route not found: {path}")),
    }
}

fn handle_json_engine_post<Req, Resp, F>(
    mut request: Request,
    state: &Arc<ServerState>,
    cancel_active_sim: bool,
    f: F,
) where
    Req: for<'de> Deserialize<'de>,
    Resp: Serialize,
    F: FnOnce(&mut WorldState, Req) -> std::result::Result<Resp, EngineError>,
{
    let body: Req = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    if cancel_active_sim {
        state.bump_sim_generation();
    }
    match state.with_world(|w| f(w, body)) {
        Ok(Ok(value)) => respond_json(request, 200, &value),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

const fn parse_optional_sim_config(
    sim_width: Option<usize>,
    sim_height: Option<usize>,
) -> std::result::Result<Option<SimConfig>, &'static str> {
    match (sim_width, sim_height) {
        (Some(w), Some(h)) => Ok(Some(SimConfig::new(w, h))),
        (None, None) => Ok(None),
        _ => Err("sim_width and sim_height must both be provided or both omitted"),
    }
}

fn handle_layer(request: Request, layer_name: &str, query: Option<&str>, state: &Arc<ServerState>) {
    let layer = match LayerId::from_str(layer_name) {
        Ok(id) => id,
        Err(err) => {
            respond_engine_error(request, &err);
            return;
        }
    };

    let month = match parse_optional_query_usize(query, "month") {
        Ok(m) => m,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    match state.with_world(|w| w.layer_binary(layer, month)) {
        Ok(Ok(bin)) => {
            let mut resp = Response::from_data(bin.bytes).with_status_code(StatusCode(200));
            add_cors_headers(&mut resp);
            push_header(&mut resp, "Content-Type", "application/octet-stream");
            push_header(&mut resp, "Cache-Control", "no-store");
            push_header(&mut resp, "X-Aether-Width", &bin.width.to_string());
            push_header(&mut resp, "X-Aether-Height", &bin.height.to_string());
            push_header(&mut resp, "X-Aether-Dtype", bin.dtype.as_str());
            push_header(&mut resp, "X-Aether-Grid", bin.grid.as_str());
            if let Some(m) = bin.month {
                push_header(&mut resp, "X-Aether-Month", &m.to_string());
            }
            let _ = request.respond(resp);
        }
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_rivers(request: Request, query: Option<&str>, state: &Arc<ServerState>) {
    let min_q = match parse_optional_query_f32(query, "min_discharge_m3ps") {
        Ok(v) => v,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    match state.with_world(|w| w.river_network(min_q)) {
        Ok(Ok(network)) => respond_json(request, 200, &network),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_inspect(request: Request, query: Option<&str>, state: &Arc<ServerState>) {
    let lat = match parse_required_query_f64(query, "lat") {
        Ok(v) => v,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let lon = match parse_required_query_f64(query, "lon") {
        Ok(v) => v,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    match state.with_world(|w| w.inspect_point(lat, lon)) {
        Ok(Ok(report)) => respond_json(request, 200, &report),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_set_planet_params(mut request: Request, state: &Arc<ServerState>) {
    let req: ParamsRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let sim_config = match parse_optional_sim_config(req.sim_width, req.sim_height) {
        Ok(cfg) => cfg,
        Err(msg) => {
            respond_error(request, 400, msg);
            return;
        }
    };
    match state.with_world(|w| w.set_planet_params(req.params, sim_config)) {
        Ok(Ok(meta)) => respond_json(request, 200, &meta),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_simulate(mut request: Request, state: &Arc<ServerState>) {
    let req: ParamsRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    let sim_config = match parse_optional_sim_config(req.sim_width, req.sim_height) {
        Ok(cfg) => cfg,
        Err(msg) => {
            respond_error(request, 400, msg);
            return;
        }
    };

    let my_gen = state.bump_sim_generation();

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let worker_state = Arc::clone(state);
    thread::spawn(move || {
        if worker_state.sim_generation.load(Ordering::Acquire) != my_gen {
            let _ = send_ndjson(
                &tx,
                &SimStreamLine::Error {
                    error: EngineError::Cancelled.to_string(),
                },
            );
            return;
        }

        // Snapshot immutable terrain/config under a short lock so compute runs lock-free.
        let snapshot =
            match worker_state.with_world(|w| w.prepare_simulation(req.params, sim_config)) {
                Ok(Ok(snap)) => snap,
                Ok(Err(err)) => {
                    let _ = send_ndjson(
                        &tx,
                        &SimStreamLine::Error {
                            error: err.to_string(),
                        },
                    );
                    return;
                }
                Err(msg) => {
                    let _ = send_ndjson(
                        &tx,
                        &SimStreamLine::Error {
                            error: msg.to_string(),
                        },
                    );
                    return;
                }
            };

        let mut observer = ChannelObserver {
            tx: &tx,
            generation: &worker_state.sim_generation,
            my_gen,
        };
        let output = match execute_simulation(&snapshot, &mut observer) {
            Ok(out) => out,
            Err(err) => {
                let _ = send_ndjson(
                    &tx,
                    &SimStreamLine::Error {
                        error: err.to_string(),
                    },
                );
                return;
            }
        };

        // Commit only if no newer simulation or terrain mutation superseded this generation.
        match worker_state.with_world(|w| {
            if worker_state.sim_generation.load(Ordering::Acquire) != my_gen {
                return Err(EngineError::Cancelled);
            }
            Ok(w.commit_simulation(output))
        }) {
            Ok(Ok(summary)) => {
                let _ = send_ndjson(&tx, &SimStreamLine::Complete { summary });
            }
            Ok(Err(err)) => {
                let _ = send_ndjson(
                    &tx,
                    &SimStreamLine::Error {
                        error: err.to_string(),
                    },
                );
            }
            Err(msg) => {
                let _ = send_ndjson(
                    &tx,
                    &SimStreamLine::Error {
                        error: msg.to_string(),
                    },
                );
            }
        }
    });

    let mut resp = Response::new(
        StatusCode(200),
        Vec::new(),
        ChannelReader::new(rx),
        None,
        None,
    );
    add_cors_headers(&mut resp);
    push_header(&mut resp, "Content-Type", "application/x-ndjson");
    push_header(&mut resp, "Cache-Control", "no-store");
    let _ = request.respond(resp);
}

fn handle_brush(mut request: Request, state: &Arc<ServerState>) {
    let stroke: BrushStroke = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    state.bump_sim_generation();
    match state.with_world(|w| w.apply_brush_patch(stroke)) {
        Ok(Ok(patch)) => respond_dirty_patch(request, &patch),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_undo_redo(request: Request, state: &Arc<ServerState>, is_redo: bool) {
    state.bump_sim_generation();
    let patch = match state.with_world(|w| {
        if is_redo {
            w.redo_patch()
        } else {
            w.undo_patch()
        }
    }) {
        Ok(p) => p,
        Err(msg) => {
            respond_error(request, 500, msg);
            return;
        }
    };

    if let Some(patch) = patch {
        respond_dirty_patch(request, &patch);
    } else {
        let mut resp = Response::empty(StatusCode(204));
        add_cors_headers(&mut resp);
        let _ = request.respond(resp);
    }
}

fn handle_import_heightmap(mut request: Request, query: Option<&str>, state: &Arc<ServerState>) {
    let target_width = match parse_optional_query_usize(query, "width") {
        Ok(Some(w)) => w,
        Ok(None) => DEFAULT_EDIT_WIDTH,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let target_height = match parse_optional_query_usize(query, "height") {
        Ok(Some(h)) => h,
        Ok(None) => DEFAULT_EDIT_HEIGHT,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let min_elevation_m = match parse_optional_query_f32(query, "min_elevation_m") {
        Ok(v) => v.unwrap_or(-5_000.0),
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let max_elevation_m = match parse_optional_query_f32(query, "max_elevation_m") {
        Ok(v) => v.unwrap_or(6_000.0),
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let sea_level_norm = match parse_optional_query_f32(query, "sea_level_norm") {
        Ok(v) => v.unwrap_or(0.45),
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let seed = match parse_optional_query_u64(query, "seed") {
        Ok(v) => v.unwrap_or(0xBA74_1AE7),
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let auto_bathymetry =
        query_param(query, "auto_bathymetry").is_some_and(|v| v == "true" || v == "1");
    let name = query_param(query, "name")
        .map(percent_decode_simple)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Imported Heightmap".to_string());

    let png_bytes = match read_binary_body(&mut request, MAX_UPLOAD_BYTES) {
        Ok(bytes) => bytes,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    let cfg = HeightmapImportConfig {
        name,
        target_width,
        target_height,
        min_elevation_m,
        max_elevation_m,
        sea_level_norm,
        auto_bathymetry,
        seed,
    };

    state.bump_sim_generation();
    match state.with_world(|w| w.import_heightmap(&png_bytes, &cfg)) {
        Ok(Ok(meta)) => respond_json(request, 200, &meta),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn respond_dirty_patch(request: Request, patch: &DirtyPatch) {
    let mut resp = Response::from_data(patch.to_wire_bytes()).with_status_code(StatusCode(200));
    add_cors_headers(&mut resp);
    push_header(&mut resp, "Content-Type", "application/octet-stream");
    push_header(&mut resp, "Cache-Control", "no-store");
    let _ = request.respond(resp);
}

fn handle_save_project(request: Request, state: &Arc<ServerState>) {
    let res = state.with_world(|w| {
        let filename = format!("{}.aether", sanitize_filename(w.name()));
        w.save_project_bytes().map(|bytes| (filename, bytes))
    });
    match res {
        Ok(Ok((filename, bytes))) => {
            let mut resp = Response::from_data(bytes).with_status_code(StatusCode(200));
            add_cors_headers(&mut resp);
            push_header(&mut resp, "Content-Type", "application/octet-stream");
            push_header(&mut resp, "X-Aether-Filename", &filename);
            push_header(&mut resp, "Cache-Control", "no-store");
            let _ = request.respond(resp);
        }
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_load_project(mut request: Request, state: &Arc<ServerState>) {
    let bytes = match read_binary_body(&mut request, MAX_UPLOAD_BYTES) {
        Ok(b) => b,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    state.bump_sim_generation();
    match state.with_world(|w| w.load_project_bytes(&bytes)) {
        Ok(Ok(meta)) => respond_json(request, 200, &meta),
        Ok(Err(err)) => respond_engine_error(request, &err),
        Err(msg) => respond_error(request, 500, msg),
    }
}

fn handle_export_download(mut request: Request, state: &Arc<ServerState>) {
    let req: ExportRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    let seq = TEMP_DOWNLOAD_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path =
        std::env::temp_dir().join(format!("aether_export_{}_{seq}.tmp", std::process::id()));
    let _guard = TempFileGuard(tmp_path.clone());

    let (filename, content_type) =
        match state.with_world(|w| w.export_download_to_file(&req, &tmp_path)) {
            Ok(Ok(meta)) => meta,
            Ok(Err(err)) => {
                respond_engine_error(request, &err);
                return;
            }
            Err(msg) => {
                respond_error(request, 500, msg);
                return;
            }
        };

    let Ok(file) = File::open(&tmp_path) else {
        respond_error(request, 500, "failed to open generated export artifact");
        return;
    };

    let mut resp = Response::from_file(file).with_status_code(StatusCode(200));
    add_cors_headers(&mut resp);
    push_header(&mut resp, "Content-Type", content_type);
    push_header(&mut resp, "X-Aether-Filename", &filename);
    push_header(&mut resp, "Cache-Control", "no-store");
    let _ = request.respond(resp);
}

struct ChannelObserver<'a> {
    tx: &'a mpsc::Sender<Vec<u8>>,
    generation: &'a AtomicU64,
    my_gen: u64,
}

impl SimObserver for ChannelObserver<'_> {
    fn on_progress(&mut self, progress: SimProgress) {
        if !self.is_cancelled() {
            let _ = send_ndjson(
                self.tx,
                &SimStreamLine::Progress {
                    progress: SimProgressEvent::from(progress),
                },
            );
        }
    }

    fn is_cancelled(&self) -> bool {
        self.generation.load(Ordering::Acquire) != self.my_gen
    }
}

struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl ChannelReader {
    const fn new(rx: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let remaining = &self.buf[self.pos..];
        let n = remaining.len().min(out.len());
        out[..n].copy_from_slice(&remaining[..n]);
        self.pos += n;
        Ok(n)
    }
}

fn send_ndjson(tx: &mpsc::Sender<Vec<u8>>, line: &SimStreamLine) -> Result<()> {
    let mut bytes = serde_json::to_vec(line).context("failed to serialize stream event")?;
    bytes.push(b'\n');
    tx.send(bytes)
        .map_err(|_| anyhow!("client disconnected from simulation stream"))
}

fn read_binary_body(
    request: &mut Request,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, String> {
    let hint = request.body_length().unwrap_or(0);
    if hint > max_bytes {
        return Err(format!("request body exceeds {max_bytes} byte limit"));
    }
    let mut bytes = Vec::with_capacity(hint);
    let mut limited = request.as_reader().take((max_bytes as u64) + 1);
    limited
        .read_to_end(&mut bytes)
        .map_err(|err| format!("failed to read binary body: {err}"))?;
    if bytes.len() > max_bytes {
        return Err(format!("request body exceeds {max_bytes} byte limit"));
    }
    Ok(bytes)
}

fn read_json_body<T: for<'de> Deserialize<'de>>(
    request: &mut Request,
) -> std::result::Result<T, String> {
    let hint = request.body_length().unwrap_or(0).min(8 * 1024 * 1024);
    let mut body = String::with_capacity(hint);
    request
        .as_reader()
        .read_to_string(&mut body)
        .map_err(|err| format!("failed to read request body: {err}"))?;
    serde_json::from_str(&body).map_err(|err| format!("invalid JSON body: {err}"))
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

fn parse_optional_query_usize(
    query: Option<&str>,
    key: &str,
) -> std::result::Result<Option<usize>, String> {
    match query_param(query, key) {
        None | Some("") => Ok(None),
        Some(raw) => raw
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("invalid integer query parameter `{key}`: `{raw}`")),
    }
}

fn parse_optional_query_u64(
    query: Option<&str>,
    key: &str,
) -> std::result::Result<Option<u64>, String> {
    match query_param(query, key) {
        None | Some("") => Ok(None),
        Some(raw) => raw
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("invalid integer query parameter `{key}`: `{raw}`")),
    }
}

fn parse_required_query_f64(query: Option<&str>, key: &str) -> std::result::Result<f64, String> {
    let raw = query_param(query, key)
        .ok_or_else(|| format!("missing required query parameter `{key}`"))?;
    raw.parse::<f64>()
        .map_err(|_| format!("invalid float query parameter `{key}`: `{raw}`"))
}

fn parse_optional_query_f32(
    query: Option<&str>,
    key: &str,
) -> std::result::Result<Option<f32>, String> {
    match query_param(query, key) {
        None | Some("") => Ok(None),
        Some(raw) => raw
            .parse::<f32>()
            .map(Some)
            .map_err(|_| format!("invalid float query parameter `{key}`: `{raw}`")),
    }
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

fn json_response<T: Serialize>(status: u16, value: &T) -> Response<io::Cursor<Vec<u8>>> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::from_data(body).with_status_code(StatusCode(status));
    push_header(&mut resp, "Content-Type", "application/json");
    push_header(&mut resp, "Cache-Control", "no-store");
    resp
}

fn respond_json<T: Serialize>(request: Request, status: u16, value: &T) {
    let mut resp = json_response(status, value);
    add_cors_headers(&mut resp);
    let _ = request.respond(resp);
}

fn respond_error(request: Request, status: u16, message: &str) {
    respond_json(
        request,
        status,
        &ErrorBody {
            error: message.to_string(),
        },
    );
}

fn respond_engine_error(request: Request, err: &EngineError) {
    let status = match err {
        EngineError::SimulationRequired => 409,
        EngineError::UnknownLayer { .. } => 404,
        EngineError::NotImplemented { .. } => 501,
        EngineError::Cancelled => 499,
        EngineError::InvalidDimensions { .. }
        | EngineError::BufferLengthMismatch { .. }
        | EngineError::InvalidParameter { .. }
        | EngineError::NonFiniteValue { .. }
        | EngineError::GridDimensionMismatch { .. }
        | EngineError::InvalidImage { .. }
        | EngineError::InvalidProject { .. }
        | EngineError::ExportFailed { .. } => 400,
        EngineError::SolverNotConverged { .. } => 500,
    };
    respond_error(request, status, &err.to_string());
}

fn add_cors_headers<R: Read>(resp: &mut Response<R>) {
    push_header(resp, "Access-Control-Allow-Origin", "*");
    push_header(resp, "Access-Control-Allow-Methods", "GET, POST, OPTIONS");
    push_header(resp, "Access-Control-Allow-Headers", "Content-Type");
    push_header(
        resp,
        "Access-Control-Expose-Headers",
        "X-Aether-Width, X-Aether-Height, X-Aether-Dtype, X-Aether-Grid, X-Aether-Month, X-Aether-Filename",
    );
}

fn push_header<R: Read>(resp: &mut Response<R>, name: &str, value: &str) {
    if let Ok(header) = Header::from_bytes(name.as_bytes(), value.as_bytes()) {
        resp.add_header(header);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing_and_channel_reader_behave_as_expected() {
        assert_eq!(split_url("/api/world/meta"), ("/api/world/meta", None));
        assert_eq!(
            split_url("/api/world/layer/temperature?month=6"),
            ("/api/world/layer/temperature", Some("month=6"))
        );
        assert_eq!(
            parse_optional_query_usize(Some("month=6"), "month").expect("valid month"),
            Some(6)
        );
        assert_eq!(
            parse_optional_query_usize(None, "month").expect("missing month is None"),
            None
        );
        assert!(parse_optional_query_usize(Some("month=abc"), "month").is_err());
        assert!(
            parse_optional_query_f32(Some("min_elevation_m=bogus"), "min_elevation_m").is_err()
        );
        assert_eq!(
            parse_optional_query_u64(Some("seed=42"), "seed").expect("valid seed"),
            Some(42)
        );
        assert!(
            (parse_required_query_f64(Some("lat=-12.5&lon=42.0"), "lat").expect("lat") + 12.5)
                .abs()
                < 1e-12
        );
        assert!(
            (parse_required_query_f64(Some("lat=-12.5&lon=42.0"), "lon").expect("lon") - 42.0)
                .abs()
                < 1e-12
        );
        assert!(parse_required_query_f64(Some("lat=10"), "lon").is_err());

        let (tx, rx) = mpsc::channel();
        tx.send(b"hello ".to_vec()).expect("send chunk 1");
        tx.send(b"world\n".to_vec()).expect("send chunk 2");
        drop(tx);

        let mut reader = ChannelReader::new(rx);
        let mut out = String::new();
        reader.read_to_string(&mut out).expect("read stream");
        assert_eq!(out, "hello world\n");
    }

    #[test]
    fn build_initial_world_and_stream_simulation_lines_work() {
        let cfg = ServeDevConfig {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_DEV_PORT,
            world: DevWorldPreset::Cordillera,
            fixtures_dir: PathBuf::from("fixtures"),
            edit_width: 32,
            edit_height: 16,
            seed: Some(123),
            pre_simulate: false,
        };
        let mut world = build_initial_world(&cfg).expect("initial world builds");
        assert!(!world.meta().has_simulation);

        let elev = world
            .layer_binary(LayerId::Elevation, None)
            .expect("elevation binary");
        assert_eq!(elev.bytes.len(), 32 * 16 * 4);
        assert!(matches!(
            world.layer_binary(LayerId::Biome, None),
            Err(EngineError::SimulationRequired)
        ));

        let (tx, rx) = mpsc::channel();
        let generation = AtomicU64::new(1);
        let mut observer = ChannelObserver {
            tx: &tx,
            generation: &generation,
            my_gen: 1,
        };
        let summary = world
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                &mut observer,
            )
            .expect("simulation succeeds");
        send_ndjson(&tx, &SimStreamLine::Complete { summary }).expect("send complete line");
        drop(tx);

        let mut reader = ChannelReader::new(rx);
        let mut ndjson = String::new();
        reader.read_to_string(&mut ndjson).expect("read ndjson");
        let lines: Vec<serde_json::Value> = ndjson
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid ndjson line"))
            .collect();
        assert!(lines.iter().any(|v| v["type"] == "progress"));
        assert_eq!(
            lines.last().and_then(|v| v["type"].as_str()),
            Some("complete")
        );

        let biome = world
            .layer_binary(LayerId::Biome, None)
            .expect("biome available after sim");
        assert_eq!(biome.bytes.len(), 32 * 16);
    }
}
