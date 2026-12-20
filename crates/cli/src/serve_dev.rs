//! Local binary HTTP dev bridge (`aether-cli serve-dev`) exposing the real Rust [`WorldState`]
//! for browser development and headless Playwright visual verification.

use std::io::{self, Read};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use aether_engine::{
    BrushStroke, CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, DirtyPatch, EngineError,
    ExportRequest, HeightmapImportConfig, LayerId, NewWorldSpec, NoopObserver, PlanetParams,
    SimConfig, SimObserver, SimProgress, SimProgressEvent, SimSummary, SyntheticWorldKind,
    ViewportBookmark, WorldState,
};
use anyhow::{Context, Result, anyhow};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::fixtures::EarthFixtures;

/// Default localhost port for `aether-cli serve-dev`.
pub(crate) const DEFAULT_DEV_PORT: u16 = 41731;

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
#[derive(Debug, Clone)]
pub(crate) struct ServeDevConfig {
    pub host: String,
    pub port: u16,
    pub world: DevWorldPreset,
    pub fixtures_dir: PathBuf,
    pub edit_width: usize,
    pub edit_height: usize,
    pub seed: Option<u64>,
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
struct SimulateRequest {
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
    cancel_sim: AtomicBool,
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
        cancel_sim: AtomicBool::new(false),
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
        (Method::Get, "/api/world/meta") => {
            let Ok(world) = state.world.lock() else {
                respond_error(request, 500, "world state lock poisoned");
                return;
            };
            let meta = world.meta();
            drop(world);
            respond_json(request, 200, &meta);
        }
        (Method::Get, "/api/world/inspect") => {
            handle_inspect(request, query, state);
        }
        (Method::Get, "/api/world/rivers") => {
            handle_rivers(request, query, state);
        }
        (Method::Get, p) if p.starts_with("/api/world/layer/") => {
            let layer_name = &p["/api/world/layer/".len()..];
            handle_layer(request, layer_name, query, state);
        }
        (Method::Post, "/api/world/simulate") => {
            handle_simulate(request, state);
        }
        (Method::Post, "/api/world/brush") => {
            handle_brush(request, state);
        }
        (Method::Post, "/api/world/undo") => {
            handle_undo_redo(request, state, false);
        }
        (Method::Post, "/api/world/redo") => {
            handle_undo_redo(request, state, true);
        }
        (Method::Post, "/api/world/new") => {
            handle_new_world(request, state);
        }
        (Method::Post, "/api/world/import-heightmap") => {
            handle_import_heightmap(request, query, state);
        }
        (Method::Post, "/api/world/rename") => {
            handle_rename_world(request, state);
        }
        (Method::Post, "/api/world/bookmarks") => {
            handle_set_bookmarks(request, state);
        }
        (Method::Get, "/api/world/project/save") => {
            handle_save_project(request, state);
        }
        (Method::Post, "/api/world/project/load") => {
            handle_load_project(request, state);
        }
        (Method::Post, "/api/world/export") => {
            handle_export(request, state);
        }
        (Method::Post, "/api/world/export-download") => {
            handle_export_download(request, state);
        }
        _ => {
            respond_error(request, 404, &format!("route not found: {path}"));
        }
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

    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.layer_binary(layer, month);
    drop(world);

    match result {
        Ok(bin) => {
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
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_rivers(request: Request, query: Option<&str>, state: &Arc<ServerState>) {
    let min_q = match query_param(query, "min_discharge_m3ps") {
        None | Some("") => None,
        Some(raw) => {
            if let Ok(v) = raw.parse::<f32>() {
                Some(v)
            } else {
                respond_error(
                    request,
                    400,
                    &format!("invalid float query parameter `min_discharge_m3ps`: `{raw}`"),
                );
                return;
            }
        }
    };

    let Ok(world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.river_network(min_q);
    drop(world);

    match result {
        Ok(network) => respond_json(request, 200, &network),
        Err(err) => respond_engine_error(request, &err),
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

    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.inspect_point(lat, lon);
    drop(world);

    match result {
        Ok(report) => respond_json(request, 200, &report),
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_simulate(mut request: Request, state: &Arc<ServerState>) {
    let req: SimulateRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    let sim_config = match (req.sim_width, req.sim_height) {
        (Some(w), Some(h)) => Some(SimConfig::new(w, h)),
        (None, None) => None,
        _ => {
            respond_error(
                request,
                400,
                "sim_width and sim_height must both be provided or both omitted",
            );
            return;
        }
    };

    // Signal any in-flight simulation to cancel before acquiring the lock.
    state.cancel_sim.store(true, Ordering::SeqCst);

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let worker_state = Arc::clone(state);
    thread::spawn(move || {
        let Ok(mut world) = worker_state.world.lock() else {
            let _ = send_ndjson(
                &tx,
                &SimStreamLine::Error {
                    error: "world state lock poisoned".to_string(),
                },
            );
            return;
        };
        worker_state.cancel_sim.store(false, Ordering::SeqCst);

        let mut observer = ChannelObserver {
            tx: &tx,
            cancel: &worker_state.cancel_sim,
        };
        match world.run_simulation(req.params, sim_config, &mut observer) {
            Ok(summary) => {
                let _ = send_ndjson(&tx, &SimStreamLine::Complete { summary });
            }
            Err(err) => {
                let _ = send_ndjson(
                    &tx,
                    &SimStreamLine::Error {
                        error: err.to_string(),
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

    state.cancel_sim.store(true, Ordering::SeqCst);
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.apply_brush_patch(stroke);
    drop(world);

    match result {
        Ok(patch) => respond_dirty_patch(request, &patch),
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_undo_redo(request: Request, state: &Arc<ServerState>, is_redo: bool) {
    state.cancel_sim.store(true, Ordering::SeqCst);
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let patch = if is_redo {
        world.redo_patch()
    } else {
        world.undo_patch()
    };
    drop(world);

    if let Some(patch) = patch {
        respond_dirty_patch(request, &patch);
    } else {
        let mut resp = Response::empty(StatusCode(204));
        add_cors_headers(&mut resp);
        let _ = request.respond(resp);
    }
}

fn handle_new_world(mut request: Request, state: &Arc<ServerState>) {
    let spec: NewWorldSpec = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    state.cancel_sim.store(true, Ordering::SeqCst);
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.create_world(&spec);
    drop(world);

    match result {
        Ok(meta) => respond_json(request, 200, &meta),
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_import_heightmap(mut request: Request, query: Option<&str>, state: &Arc<ServerState>) {
    let target_width = match parse_optional_query_usize(query, "width") {
        Ok(Some(w)) => w,
        Ok(None) => aether_engine::DEFAULT_EDIT_WIDTH,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let target_height = match parse_optional_query_usize(query, "height") {
        Ok(Some(h)) => h,
        Ok(None) => aether_engine::DEFAULT_EDIT_HEIGHT,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let min_elevation_m = parse_optional_query_f32(query, "min_elevation_m").unwrap_or(-5_000.0);
    let max_elevation_m = parse_optional_query_f32(query, "max_elevation_m").unwrap_or(6_000.0);
    let sea_level_norm = parse_optional_query_f32(query, "sea_level_norm").unwrap_or(0.45);
    let auto_bathymetry =
        query_param(query, "auto_bathymetry").is_some_and(|v| v == "true" || v == "1");
    let name = query_param(query, "name")
        .map(percent_decode_simple)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Imported Heightmap".to_string());

    let mut png_bytes = Vec::new();
    if let Err(err) = request.as_reader().read_to_end(&mut png_bytes) {
        respond_error(request, 400, &format!("failed to read PNG body: {err}"));
        return;
    }

    let cfg = HeightmapImportConfig {
        name,
        target_width,
        target_height,
        min_elevation_m,
        max_elevation_m,
        sea_level_norm,
        auto_bathymetry,
        seed: 0xBA74_1AE7,
    };

    state.cancel_sim.store(true, Ordering::SeqCst);
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.import_heightmap(&png_bytes, &cfg);
    drop(world);

    match result {
        Ok(meta) => respond_json(request, 200, &meta),
        Err(err) => respond_engine_error(request, &err),
    }
}

fn respond_dirty_patch(request: Request, patch: &DirtyPatch) {
    let mut resp = Response::from_data(patch.to_wire_bytes()).with_status_code(StatusCode(200));
    add_cors_headers(&mut resp);
    push_header(&mut resp, "Content-Type", "application/octet-stream");
    push_header(&mut resp, "Cache-Control", "no-store");
    let _ = request.respond(resp);
}

fn handle_rename_world(mut request: Request, state: &Arc<ServerState>) {
    let body: RenameWorldRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let meta = world.rename_world(body.name);
    drop(world);
    respond_json(request, 200, &meta);
}

fn handle_set_bookmarks(mut request: Request, state: &Arc<ServerState>) {
    let body: SetBookmarksRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.set_bookmarks(body.bookmarks);
    drop(world);
    match result {
        Ok(meta) => respond_json(request, 200, &meta),
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_save_project(request: Request, state: &Arc<ServerState>) {
    let Ok(world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let filename = format!("{}.aether", slugify_name(&world.meta().name));
    let result = world.save_project_bytes();
    drop(world);
    match result {
        Ok(bytes) => {
            let mut resp = Response::from_data(bytes).with_status_code(StatusCode(200));
            add_cors_headers(&mut resp);
            push_header(&mut resp, "Content-Type", "application/octet-stream");
            push_header(&mut resp, "X-Aether-Filename", &filename);
            push_header(&mut resp, "Cache-Control", "no-store");
            let _ = request.respond(resp);
        }
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_load_project(mut request: Request, state: &Arc<ServerState>) {
    let mut bytes = Vec::new();
    if let Err(err) = request.as_reader().read_to_end(&mut bytes) {
        respond_error(
            request,
            400,
            &format!("failed to read project archive: {err}"),
        );
        return;
    }
    state.cancel_sim.store(true, Ordering::SeqCst);
    let Ok(mut world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.load_project_bytes(&bytes);
    drop(world);
    match result {
        Ok(meta) => respond_json(request, 200, &meta),
        Err(err) => respond_engine_error(request, &err),
    }
}

fn handle_export(mut request: Request, state: &Arc<ServerState>) {
    let req: ExportRequest = match read_json_body(&mut request) {
        Ok(parsed) => parsed,
        Err(msg) => {
            respond_error(request, 400, &msg);
            return;
        }
    };

    let Ok(world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.export_file(&req);
    drop(world);

    match result {
        Ok(report) => respond_json(request, 200, &report),
        Err(err) => respond_engine_error(request, &err),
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

    let Ok(world) = state.world.lock() else {
        respond_error(request, 500, "world state lock poisoned");
        return;
    };
    let result = world.export_to_bytes(&req);
    drop(world);

    match result {
        Ok(out) => {
            let mut resp = Response::from_data(out.bytes).with_status_code(StatusCode(200));
            add_cors_headers(&mut resp);
            push_header(&mut resp, "Content-Type", out.content_type);
            push_header(&mut resp, "X-Aether-Filename", &out.filename);
            push_header(&mut resp, "Cache-Control", "no-store");
            let _ = request.respond(resp);
        }
        Err(err) => respond_engine_error(request, &err),
    }
}

fn slugify_name(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('_');
    if trimmed.is_empty() {
        "world".to_string()
    } else {
        trimmed.to_string()
    }
}

struct ChannelObserver<'a> {
    tx: &'a mpsc::Sender<Vec<u8>>,
    cancel: &'a AtomicBool,
}

impl SimObserver for ChannelObserver<'_> {
    fn on_progress(&mut self, progress: SimProgress) {
        let _ = send_ndjson(
            self.tx,
            &SimStreamLine::Progress {
                progress: SimProgressEvent::from(progress),
            },
        );
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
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

fn read_json_body<T: for<'de> Deserialize<'de>>(request: &mut Request) -> Result<T, String> {
    let mut body = String::new();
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

fn parse_optional_query_usize(query: Option<&str>, key: &str) -> Result<Option<usize>, String> {
    match query_param(query, key) {
        None | Some("") => Ok(None),
        Some(raw) => raw
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("invalid integer query parameter `{key}`: `{raw}`")),
    }
}

fn parse_required_query_f64(query: Option<&str>, key: &str) -> Result<f64, String> {
    let raw = query_param(query, key)
        .ok_or_else(|| format!("missing required query parameter `{key}`"))?;
    raw.parse::<f64>()
        .map_err(|_| format!("invalid float query parameter `{key}`: `{raw}`"))
}

fn parse_optional_query_f32(query: Option<&str>, key: &str) -> Option<f32> {
    query_param(query, key)?.parse::<f32>().ok()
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
        let cancel = AtomicBool::new(false);
        let mut observer = ChannelObserver {
            tx: &tx,
            cancel: &cancel,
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
