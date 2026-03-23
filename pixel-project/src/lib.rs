use image::imageops::{self, FilterType};
use image::{ImageBuffer, ImageReader, Rgba, RgbaImage};
use pixel_core::{CoreError, Document, Layer, apply_batch as apply_core_batch};
use pixel_ops::{
    ExecResponse, OperationBatch, OperationError, PaletteMode, PaletteSpec, Rect, Rgba8, Size,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FORMAT_VERSION: u32 = 1;
pub const SNAPSHOT_INTERVAL: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFit {
    Stretch,
    Contain,
    Cover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportResample {
    Nearest,
    Triangle,
    CatmullRom,
    Gaussian,
    Lanczos3,
}

#[derive(Debug, Clone)]
pub struct ImportImageOptions {
    pub canvas_size: Option<Size>,
    pub fit: ImportFit,
    pub resample: ImportResample,
    pub layer_name: Option<String>,
}

impl Default for ImportImageOptions {
    fn default() -> Self {
        Self {
            canvas_size: None,
            fit: ImportFit::Contain,
            resample: ImportResample::Triangle,
            layer_name: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerManifest {
    pub id: String,
    pub name: String,
    pub visible: bool,
    pub opacity: u8,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectManifest {
    pub version: u32,
    pub project_id: String,
    pub width: u32,
    pub height: u32,
    pub background: Rgba8,
    pub current_revision: u64,
    pub max_revision: u64,
    pub active_layer_id: Option<String>,
    pub next_layer_index: u64,
    pub layers: Vec<LayerManifest>,
    pub palette_mode: PaletteMode,
    pub snapshot_interval: u64,
    pub last_snapshot: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub revision: u64,
    pub created_unix_ms: u128,
    pub batch: OperationBatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSnapshot {
    pub revision: u64,
    pub document: Document,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectOutput {
    pub project_id: String,
    pub width: u32,
    pub height: u32,
    pub current_revision: u64,
    pub max_revision: u64,
    pub active_layer_id: Option<String>,
    pub layers: Vec<LayerManifest>,
    pub palette: PaletteSpec,
    pub history_entries: usize,
    pub snapshot_interval: u64,
    pub last_snapshot: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryOutput {
    pub current_revision: u64,
    pub max_revision: u64,
    pub entries: Vec<HistoryEntry>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("{code}: {message}")]
    Structured {
        code: String,
        message: String,
        op_index: Option<usize>,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Image(#[from] image::ImageError),
}

impl ProjectError {
    pub fn structured(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Structured {
            code: code.into(),
            message: message.into(),
            op_index: None,
        }
    }

    pub fn code(&self) -> String {
        match self {
            ProjectError::Structured { code, .. } => code.clone(),
            ProjectError::Io(_) => "io_error".to_owned(),
            ProjectError::Json(_) => "json_error".to_owned(),
            ProjectError::Image(_) => "image_error".to_owned(),
        }
    }

    pub fn message(&self) -> String {
        self.to_string()
    }

    pub fn op_index(&self) -> Option<usize> {
        match self {
            ProjectError::Structured { op_index, .. } => *op_index,
            ProjectError::Io(_) | ProjectError::Json(_) | ProjectError::Image(_) => None,
        }
    }
}

pub fn init_project(path: &Path, size: Size) -> Result<ProjectManifest, ProjectError> {
    if size.width == 0 || size.height == 0 {
        return Err(ProjectError::structured(
            "invalid_canvas_size",
            "canvas width and height must be greater than zero",
        ));
    }
    let document = Document::new(size);
    create_project_from_document(path, document, None)
}

pub fn inspect_project(path: &Path) -> Result<InspectOutput, ProjectError> {
    let state = load_state(path)?;
    Ok(InspectOutput {
        project_id: state.manifest.project_id.clone(),
        width: state.document.size.width,
        height: state.document.size.height,
        current_revision: state.manifest.current_revision,
        max_revision: state.manifest.max_revision,
        active_layer_id: state.document.active_layer_id.clone(),
        layers: state.manifest.layers.clone(),
        palette: state.document.palette.clone(),
        history_entries: state.history.len(),
        snapshot_interval: state.manifest.snapshot_interval,
        last_snapshot: state.manifest.last_snapshot,
    })
}

pub fn history(path: &Path) -> Result<HistoryOutput, ProjectError> {
    let state = load_state(path)?;
    Ok(HistoryOutput {
        current_revision: state.manifest.current_revision,
        max_revision: state.manifest.max_revision,
        entries: state.history,
    })
}

pub fn load_document(path: &Path) -> Result<Document, ProjectError> {
    Ok(load_state(path)?.document)
}

pub fn import_image_to_project(
    path: &Path,
    input: &Path,
    options: &ImportImageOptions,
) -> Result<ProjectManifest, ProjectError> {
    let source = ImageReader::open(input)?.decode()?.to_rgba8();
    let canvas_size = options.canvas_size.unwrap_or(Size {
        width: source.width(),
        height: source.height(),
    });
    if canvas_size.width == 0 || canvas_size.height == 0 {
        return Err(ProjectError::structured(
            "invalid_canvas_size",
            "canvas width and height must be greater than zero",
        ));
    }

    let filter = options.resample.to_filter_type();
    let imported = render_import_canvas(&source, canvas_size, options.fit, filter);

    let mut document = Document::new(canvas_size);
    let layer_name = options
        .layer_name
        .clone()
        .or_else(|| {
            input
                .file_stem()
                .and_then(|value| value.to_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "imported".to_owned());
    document.layers[0].name = layer_name;
    document.layers[0].pixels = rgba_image_to_pixels(&imported);

    create_project_from_document(
        path,
        document,
        Some(input.canonicalize().unwrap_or_else(|_| input.to_path_buf())),
    )
}

pub fn exec_batch(path: &Path, batch: &OperationBatch) -> Result<ExecResponse, ProjectError> {
    let dry_run = batch.options.dry_run;
    let _lock = if dry_run {
        None
    } else {
        Some(ProjectLock::acquire(path)?)
    };
    let mut state = load_state(path)?;

    let replay_batch = normalized_batch(batch);
    let outcome = apply_core_batch(&state.document, &replay_batch, Some(path))
        .map_err(project_error_from_core)?;
    if dry_run {
        return Ok(success_response(
            Some(state.manifest.current_revision),
            outcome.changed_bbox,
            outcome.warnings,
            true,
            Vec::new(),
        ));
    }

    if state.manifest.current_revision < state.manifest.max_revision {
        state
            .history
            .truncate(state.manifest.current_revision as usize);
        prune_snapshots(path, state.manifest.current_revision)?;
        state.manifest.max_revision = state.manifest.current_revision;
    }

    state.document = outcome.document;
    let next_revision = state.manifest.current_revision + 1;
    state.manifest.current_revision = next_revision;
    state.manifest.max_revision = next_revision;
    sync_manifest_from_document(&mut state.manifest, &state.document);
    state.history.push(HistoryEntry {
        revision: next_revision,
        created_unix_ms: unix_ms(),
        batch: normalized_batch_without_dry_run(batch),
    });

    write_history(path, &state.history)?;
    write_palette(path, &state.document.palette)?;
    write_layers(path, &state.manifest.layers, &state.document)?;
    maybe_write_snapshot(path, &mut state.manifest, &state.document)?;
    write_manifest(path, &state.manifest)?;

    Ok(success_response(
        Some(next_revision),
        outcome.changed_bbox,
        outcome.warnings,
        false,
        vec![rendered_layers_artifact(path)],
    ))
}

pub fn undo(path: &Path, steps: u64) -> Result<ExecResponse, ProjectError> {
    move_revision(path, steps, RevisionDirection::Backward)
}

pub fn redo(path: &Path, steps: u64) -> Result<ExecResponse, ProjectError> {
    move_revision(path, steps, RevisionDirection::Forward)
}

fn move_revision(
    path: &Path,
    steps: u64,
    direction: RevisionDirection,
) -> Result<ExecResponse, ProjectError> {
    let _lock = ProjectLock::acquire(path)?;
    let mut state = load_state(path)?;
    let target_revision = match direction {
        RevisionDirection::Backward => state.manifest.current_revision.saturating_sub(steps),
        RevisionDirection::Forward => {
            (state.manifest.current_revision + steps).min(state.manifest.max_revision)
        }
    };
    let document = reconstruct_document(path, &state, target_revision)?;
    state.manifest.current_revision = target_revision;
    state.document = document;
    sync_manifest_from_document(&mut state.manifest, &state.document);
    write_palette(path, &state.document.palette)?;
    write_layers(path, &state.manifest.layers, &state.document)?;
    write_manifest(path, &state.manifest)?;
    Ok(success_response(
        Some(target_revision),
        Some(Rect {
            x: 0,
            y: 0,
            width: state.document.size.width,
            height: state.document.size.height,
        }),
        Vec::new(),
        false,
        vec![rendered_layers_artifact(path)],
    ))
}

#[derive(Debug)]
struct LoadedState {
    manifest: ProjectManifest,
    document: Document,
    history: Vec<HistoryEntry>,
}

fn load_state(path: &Path) -> Result<LoadedState, ProjectError> {
    let manifest = read_manifest(path)?;
    let palette = read_palette(path)?;
    let mut layers = Vec::with_capacity(manifest.layers.len());
    for layer in &manifest.layers {
        layers.push(load_layer(
            path,
            layer,
            Size {
                width: manifest.width,
                height: manifest.height,
            },
        )?);
    }
    let document = Document {
        size: Size {
            width: manifest.width,
            height: manifest.height,
        },
        background: manifest.background,
        layers,
        active_layer_id: manifest.active_layer_id.clone(),
        palette,
        next_layer_index: manifest.next_layer_index,
    };
    Ok(LoadedState {
        history: read_history(path)?,
        manifest,
        document,
    })
}

fn reconstruct_document(
    path: &Path,
    state: &LoadedState,
    target_revision: u64,
) -> Result<Document, ProjectError> {
    let snapshot_revision = newest_snapshot_revision(path, target_revision)?;
    let mut document = read_snapshot(path, snapshot_revision)?.document;
    for entry in state
        .history
        .iter()
        .filter(|entry| entry.revision > snapshot_revision && entry.revision <= target_revision)
    {
        let outcome = apply_core_batch(&document, &entry.batch, Some(path))
            .map_err(project_error_from_core)?;
        document = outcome.document;
    }
    Ok(document)
}

fn newest_snapshot_revision(path: &Path, target_revision: u64) -> Result<u64, ProjectError> {
    let mut best = 0;
    for entry in fs::read_dir(snapshots_dir(path))? {
        let entry = entry?;
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if !file_name.ends_with(".json") {
            continue;
        }
        let revision = file_name.trim_end_matches(".json").parse::<u64>().ok();
        if let Some(revision) = revision {
            if revision <= target_revision && revision >= best {
                best = revision;
            }
        }
    }
    Ok(best)
}

fn maybe_write_snapshot(
    path: &Path,
    manifest: &mut ProjectManifest,
    document: &Document,
) -> Result<(), ProjectError> {
    if manifest.current_revision % manifest.snapshot_interval == 0 {
        write_snapshot(path, manifest.current_revision, document)?;
        manifest.last_snapshot = Some(manifest.current_revision);
    }
    Ok(())
}

fn write_snapshot(path: &Path, revision: u64, document: &Document) -> Result<(), ProjectError> {
    let snapshot = ProjectSnapshot {
        revision,
        document: document.clone(),
    };
    let json = serde_json::to_string_pretty(&snapshot)?;
    fs::write(snapshot_path(path, revision), json)?;
    Ok(())
}

fn read_snapshot(path: &Path, revision: u64) -> Result<ProjectSnapshot, ProjectError> {
    let file = fs::read_to_string(snapshot_path(path, revision))?;
    Ok(serde_json::from_str(&file)?)
}

fn write_manifest(path: &Path, manifest: &ProjectManifest) -> Result<(), ProjectError> {
    let json = serde_json::to_string_pretty(manifest)?;
    fs::write(manifest_path(path), json)?;
    Ok(())
}

fn read_manifest(path: &Path) -> Result<ProjectManifest, ProjectError> {
    let file = fs::read_to_string(manifest_path(path))?;
    Ok(serde_json::from_str(&file)?)
}

fn write_palette(path: &Path, palette: &PaletteSpec) -> Result<(), ProjectError> {
    let json = serde_json::to_string_pretty(palette)?;
    fs::write(palette_path(path), json)?;
    Ok(())
}

fn read_palette(path: &Path) -> Result<PaletteSpec, ProjectError> {
    let file = fs::read_to_string(palette_path(path))?;
    Ok(serde_json::from_str(&file)?)
}

fn write_history(path: &Path, entries: &[HistoryEntry]) -> Result<(), ProjectError> {
    let mut file = File::create(history_path(path))?;
    for entry in entries {
        writeln!(file, "{}", serde_json::to_string(entry)?)?;
    }
    Ok(())
}

fn read_history(path: &Path) -> Result<Vec<HistoryEntry>, ProjectError> {
    let history_path = history_path(path);
    if !history_path.exists() {
        return Ok(Vec::new());
    }
    let file = File::open(history_path)?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        entries.push(serde_json::from_str(&line)?);
    }
    Ok(entries)
}

fn write_layers(
    path: &Path,
    manifests: &[LayerManifest],
    document: &Document,
) -> Result<(), ProjectError> {
    fs::create_dir_all(layers_dir(path))?;
    let expected: std::collections::HashSet<_> =
        manifests.iter().map(|layer| layer.path.clone()).collect();
    for entry in fs::read_dir(layers_dir(path))? {
        let entry = entry?;
        let relative = format!("layers/{}", entry.file_name().to_string_lossy());
        if !expected.contains(&relative) {
            fs::remove_file(entry.path())?;
        }
    }

    for (layer, layer_manifest) in document.layers.iter().zip(manifests.iter()) {
        let mut image =
            ImageBuffer::<Rgba<u8>, Vec<u8>>::new(document.size.width, document.size.height);
        for y in 0..document.size.height {
            for x in 0..document.size.width {
                let index = y as usize * document.size.width as usize + x as usize;
                let pixel = layer.pixels[index];
                image.put_pixel(x, y, Rgba([pixel.r, pixel.g, pixel.b, pixel.a]));
            }
        }
        image.save(path.join(&layer_manifest.path))?;
    }
    Ok(())
}

fn load_layer(path: &Path, manifest: &LayerManifest, size: Size) -> Result<Layer, ProjectError> {
    let image = ImageReader::open(path.join(&manifest.path))?
        .decode()?
        .to_rgba8();
    if image.width() != size.width || image.height() != size.height {
        return Err(ProjectError::structured(
            "layer_size_mismatch",
            format!("layer {} size does not match project manifest", manifest.id),
        ));
    }
    let pixels = image
        .pixels()
        .map(|pixel| Rgba8 {
            r: pixel.0[0],
            g: pixel.0[1],
            b: pixel.0[2],
            a: pixel.0[3],
        })
        .collect();
    Ok(Layer {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        visible: manifest.visible,
        opacity: manifest.opacity,
        pixels,
    })
}

fn prune_snapshots(path: &Path, keep_until_revision: u64) -> Result<(), ProjectError> {
    for entry in fs::read_dir(snapshots_dir(path))? {
        let entry = entry?;
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let Some(revision) = file_name.trim_end_matches(".json").parse::<u64>().ok() else {
            continue;
        };
        if revision > keep_until_revision {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn project_error_from_core(error: CoreError) -> ProjectError {
    ProjectError::Structured {
        code: error.code,
        message: error.message,
        op_index: error.op_index,
    }
}

fn success_response(
    revision: Option<u64>,
    changed_bbox: Option<Rect>,
    warnings: Vec<pixel_ops::OperationWarning>,
    dry_run: bool,
    artifacts: Vec<String>,
) -> ExecResponse {
    ExecResponse {
        ok: true,
        revision,
        changed_bbox,
        warnings,
        artifacts,
        error: None,
        dry_run,
    }
}

pub fn failure_response(error: &ProjectError) -> ExecResponse {
    ExecResponse {
        ok: false,
        revision: None,
        changed_bbox: None,
        warnings: Vec::new(),
        artifacts: Vec::new(),
        error: Some(OperationError {
            code: error.code(),
            message: error.message(),
            op_index: error.op_index(),
        }),
        dry_run: false,
    }
}

fn normalized_batch(batch: &OperationBatch) -> OperationBatch {
    let mut normalized = batch.clone();
    normalized.options.dry_run = batch.options.dry_run;
    normalized
}

fn normalized_batch_without_dry_run(batch: &OperationBatch) -> OperationBatch {
    let mut normalized = batch.clone();
    normalized.options.dry_run = false;
    normalized
}

fn sync_manifest_from_document(manifest: &mut ProjectManifest, document: &Document) {
    manifest.width = document.size.width;
    manifest.height = document.size.height;
    manifest.background = document.background;
    manifest.active_layer_id = document.active_layer_id.clone();
    manifest.next_layer_index = document.next_layer_index;
    manifest.palette_mode = document.palette.mode;
    manifest.layers = document
        .layers
        .iter()
        .map(|layer| LayerManifest {
            id: layer.id.clone(),
            name: layer.name.clone(),
            visible: layer.visible,
            opacity: layer.opacity,
            path: format!("layers/{}.png", layer.id),
        })
        .collect();
}

fn default_manifest(document: &Document) -> ProjectManifest {
    let mut manifest = ProjectManifest {
        version: FORMAT_VERSION,
        project_id: new_project_id(),
        width: document.size.width,
        height: document.size.height,
        background: document.background,
        current_revision: 0,
        max_revision: 0,
        active_layer_id: document.active_layer_id.clone(),
        next_layer_index: document.next_layer_index,
        layers: Vec::new(),
        palette_mode: document.palette.mode,
        snapshot_interval: SNAPSHOT_INTERVAL,
        last_snapshot: None,
        imported_from: None,
    };
    sync_manifest_from_document(&mut manifest, document);
    manifest
}

fn new_project_id() -> String {
    format!("project-{}", unix_ms())
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn manifest_path(path: &Path) -> PathBuf {
    path.join("manifest.json")
}

fn palette_path(path: &Path) -> PathBuf {
    path.join("palette.json")
}

fn history_path(path: &Path) -> PathBuf {
    path.join("history.ndjson")
}

fn layers_dir(path: &Path) -> PathBuf {
    path.join("layers")
}

fn snapshots_dir(path: &Path) -> PathBuf {
    path.join("snapshots")
}

fn snapshot_path(path: &Path, revision: u64) -> PathBuf {
    snapshots_dir(path).join(format!("{revision}.json"))
}

fn lock_path(path: &Path) -> PathBuf {
    path.join("lock")
}

fn rendered_layers_artifact(path: &Path) -> String {
    path.join("layers").display().to_string()
}

struct ProjectLock {
    path: PathBuf,
}

impl ProjectLock {
    fn acquire(project_root: &Path) -> Result<Self, ProjectError> {
        let path = lock_path(project_root);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                writeln!(file, "pid={} time={}", std::process::id(), unix_ms())?;
                Ok(Self { path })
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(ProjectError::structured(
                    "project_locked",
                    "another writer currently holds the project lock",
                ))
            }
            Err(error) => Err(ProjectError::Io(error)),
        }
    }
}

impl Drop for ProjectLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

enum RevisionDirection {
    Backward,
    Forward,
}

impl ImportResample {
    fn to_filter_type(self) -> FilterType {
        match self {
            ImportResample::Nearest => FilterType::Nearest,
            ImportResample::Triangle => FilterType::Triangle,
            ImportResample::CatmullRom => FilterType::CatmullRom,
            ImportResample::Gaussian => FilterType::Gaussian,
            ImportResample::Lanczos3 => FilterType::Lanczos3,
        }
    }
}

fn create_project_from_document(
    path: &Path,
    document: Document,
    imported_from: Option<PathBuf>,
) -> Result<ProjectManifest, ProjectError> {
    prepare_new_project_dir(path)?;
    let mut manifest = default_manifest(&document);
    manifest.project_id = new_project_id();
    manifest.imported_from = imported_from.map(|value| value.display().to_string());
    write_palette(path, &document.palette)?;
    write_layers(path, &manifest.layers, &document)?;
    write_manifest(path, &manifest)?;
    write_history(path, &[])?;
    write_snapshot(path, 0, &document)?;
    manifest.last_snapshot = Some(0);
    write_manifest(path, &manifest)?;
    Ok(manifest)
}

fn prepare_new_project_dir(path: &Path) -> Result<(), ProjectError> {
    if path.exists() {
        if path.is_file() {
            return Err(ProjectError::structured(
                "invalid_project_path",
                "project path exists and is a file",
            ));
        }
        if fs::read_dir(path)?.next().is_some() {
            return Err(ProjectError::structured(
                "project_exists",
                "project directory already exists and is not empty",
            ));
        }
    }
    fs::create_dir_all(layers_dir(path))?;
    fs::create_dir_all(snapshots_dir(path))?;
    Ok(())
}

fn render_import_canvas(
    source: &RgbaImage,
    canvas_size: Size,
    fit: ImportFit,
    filter: FilterType,
) -> RgbaImage {
    if canvas_size.width == source.width()
        && canvas_size.height == source.height()
        && fit == ImportFit::Stretch
    {
        return source.clone();
    }

    let (target_width, target_height) = fit_dimensions(
        source.width(),
        source.height(),
        canvas_size.width,
        canvas_size.height,
        fit,
    );
    let resized = imageops::resize(source, target_width, target_height, filter);
    let mut canvas = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_pixel(
        canvas_size.width,
        canvas_size.height,
        Rgba([0, 0, 0, 0]),
    );
    let offset_x = (canvas_size.width as i64 - resized.width() as i64) / 2;
    let offset_y = (canvas_size.height as i64 - resized.height() as i64) / 2;

    for src_y in 0..resized.height() as i64 {
        for src_x in 0..resized.width() as i64 {
            let dst_x = src_x + offset_x;
            let dst_y = src_y + offset_y;
            if dst_x >= 0
                && dst_y >= 0
                && dst_x < canvas_size.width as i64
                && dst_y < canvas_size.height as i64
            {
                let pixel = *resized.get_pixel(src_x as u32, src_y as u32);
                canvas.put_pixel(dst_x as u32, dst_y as u32, pixel);
            }
        }
    }

    canvas
}

fn fit_dimensions(
    source_width: u32,
    source_height: u32,
    canvas_width: u32,
    canvas_height: u32,
    fit: ImportFit,
) -> (u32, u32) {
    match fit {
        ImportFit::Stretch => (canvas_width.max(1), canvas_height.max(1)),
        ImportFit::Contain | ImportFit::Cover => {
            let scale_x = canvas_width as f64 / source_width.max(1) as f64;
            let scale_y = canvas_height as f64 / source_height.max(1) as f64;
            let scale = match fit {
                ImportFit::Contain => scale_x.min(scale_y),
                ImportFit::Cover => scale_x.max(scale_y),
                ImportFit::Stretch => unreachable!(),
            };
            let width = match fit {
                ImportFit::Contain => (source_width as f64 * scale).floor() as u32,
                ImportFit::Cover => (source_width as f64 * scale).ceil() as u32,
                ImportFit::Stretch => unreachable!(),
            }
            .max(1);
            let height = match fit {
                ImportFit::Contain => (source_height as f64 * scale).floor() as u32,
                ImportFit::Cover => (source_height as f64 * scale).ceil() as u32,
                ImportFit::Stretch => unreachable!(),
            }
            .max(1);
            (width, height)
        }
    }
}

fn rgba_image_to_pixels(image: &RgbaImage) -> Vec<Rgba8> {
    image
        .pixels()
        .map(|pixel| Rgba8 {
            r: pixel.0[0],
            g: pixel.0[1],
            b: pixel.0[2],
            a: pixel.0[3],
        })
        .collect()
}
