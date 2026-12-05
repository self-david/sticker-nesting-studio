mod ai;
mod archive;
mod contour;
mod db;
mod importer;
mod nest;
mod optimize;
mod pdf;
mod project;
mod publish;
mod templates;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, State};

pub struct AppState {
    /// Shared so the heavy import can read and write rows from its own thread.
    pub conn: Arc<Mutex<Connection>>,
    pub root: PathBuf,
    /// Set while an import runs: the loop stops after the file in hand.
    pub cancel_import: Arc<AtomicBool>,
    /// Which saved key the next AI request starts from.
    pub ai_cursor: Mutex<usize>,
    /// Keys Groq has throttled, with the moment they can be used again.
    pub ai_cooldowns: Mutex<HashMap<String, Instant>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportFailure {
    path: String,
    message: String,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct ImportReport {
    imported_ids: Vec<String>,
    errors: Vec<ImportFailure>,
    /// Paths of files the library already held, left out unless asked twice.
    duplicates: Vec<String>,
    cancelled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryInfo {
    root: String,
    count: i64,
    bytes: i64,
}

/// Progress of an import: one event per file.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportProgress {
    done: usize,
    total: usize,
}

/// What the library already has, so a repeat costs no copy and no row.
/// Rows imported before the hash column existed fall back to extension plus
/// byte size, which is only ever a question to the user, never a silent skip.
struct KnownIndex {
    hashes: HashSet<String>,
    legacy: HashSet<String>,
}

impl KnownIndex {
    fn build(files: Vec<db::KnownFile>) -> Self {
        let mut hashes = HashSet::new();
        let mut legacy = HashSet::new();
        for file in files {
            if file.hash.is_empty() {
                legacy.insert(legacy_key(&file.ext, file.size_bytes));
            } else {
                hashes.insert(file.hash);
            }
        }
        KnownIndex { hashes, legacy }
    }

    fn holds(&self, hash: &str, size: &str) -> bool {
        self.hashes.contains(hash) || self.legacy.contains(size)
    }

    fn remember(&mut self, hash: &str) {
        self.hashes.insert(hash.to_string());
    }
}

/// Fingerprint of a row that carries no hash yet.
fn legacy_key(ext: &str, bytes: i64) -> String {
    format!("{}|{}", ext.to_ascii_lowercase(), bytes)
}

/// A file copied, measured and thumbnailed, waiting only for its row.
struct Prepared {
    id: String,
    source: String,
    name: String,
    file_name: String,
    ext: String,
    hash: String,
    probe: importer::Probe,
    size_bytes: i64,
}

struct Batch {
    prepared: Vec<Prepared>,
    duplicates: Vec<String>,
    errors: Vec<ImportFailure>,
    cancelled: bool,
}

/// Everything expensive about an import happens here, off the UI thread: the
/// hash, the copy, the density read, the margin trim and the thumbnail. The
/// rows are written by the caller, which owns the connection.
fn prepare_batch(
    app: tauri::AppHandle,
    root: PathBuf,
    paths: Vec<String>,
    mut known: KnownIndex,
    allow_duplicates: bool,
    cancel: Arc<AtomicBool>,
) -> Batch {
    let files = root.join("files");
    let thumbs = root.join("thumbs");
    let total = paths.len();
    let mut batch = Batch {
        prepared: Vec::new(),
        duplicates: Vec::new(),
        errors: Vec::new(),
        cancelled: false,
    };

    for (index, raw) in paths.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            batch.cancelled = true;
            break;
        }
        let src = PathBuf::from(&raw);
        let _ = app.emit(
            "import:progress",
            ImportProgress {
                done: index,
                total,
            },
        );

        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !importer::allowed_ext(&ext) {
            batch.errors.push(ImportFailure {
                path: raw,
                message: "Formato no compatible (PNG, SVG, JPG o WebP)".into(),
            });
            continue;
        }
        if !src.is_file() {
            batch.errors.push(ImportFailure {
                path: raw,
                message: "El archivo no existe".into(),
            });
            continue;
        }

        let bytes = match fs::read(&src) {
            Ok(bytes) => bytes,
            Err(e) => {
                batch.errors.push(ImportFailure {
                    path: raw,
                    message: format!("No se pudo leer: {e}"),
                });
                continue;
            }
        };
        let hash = importer::hash_bytes(&bytes);
        // The size read here is the source file's, which is what a row from
        // before the hash column recorded.
        let size = legacy_key(&ext, bytes.len() as i64);
        if !allow_duplicates && known.holds(&hash, &size) {
            batch.duplicates.push(raw);
            continue;
        }

        let id = uuid::Uuid::new_v4().to_string();
        // An SVG is rasterised once, at print resolution, and stored as PNG:
        // the sheet then never has to render a vector again.
        let (stored_bytes, stored_ext) = match optimize::prepare_bytes(&bytes, &ext) {
            Ok(value) => value,
            Err(message) => {
                batch.errors.push(ImportFailure {
                    path: raw,
                    message,
                });
                continue;
            }
        };
        let dest = importer::target_file(&files, &id, &stored_ext);
        if let Err(e) = fs::write(&dest, &stored_bytes) {
            batch.errors.push(ImportFailure {
                path: raw,
                message: format!("No se pudo copiar: {e}"),
            });
            continue;
        }

        match importer::probe(&dest, &stored_ext, &thumbs, &id) {
            Ok(probe) => {
                // After the trim: the stored bytes are the tight ones.
                if stored_ext == "png" {
                    let _ = optimize::optimize_file(&dest);
                    if probe.has_alpha {
                        let _ = optimize::optimize_file(&thumbs.join(format!("{id}.png")));
                    }
                }
                let stem = src
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let clean = importer::sanitize_name(&stem);
                let size_bytes = fs::metadata(&dest).map(|m| m.len() as i64).unwrap_or(0);
                let file_name = dest
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                known.remember(&hash);
                batch.prepared.push(Prepared {
                    id,
                    source: raw,
                    name: clean,
                    file_name,
                    ext: stored_ext,
                    hash,
                    probe,
                    size_bytes,
                });
            }
            Err(message) => {
                remove_artwork(&root, &id, &dest);
                batch.errors.push(ImportFailure {
                    path: raw,
                    message,
                });
            }
        }
    }

    // A cancelled batch never reaches the last file on its own.
    if batch.cancelled {
        let done = batch.prepared.len() + batch.duplicates.len() + batch.errors.len();
        let _ = app.emit("import:progress", ImportProgress { done, total });
    }
    batch
}

fn remove_artwork(root: &Path, id: &str, dest: &Path) {
    let _ = fs::remove_file(dest);
    let _ = fs::remove_file(root.join("thumbs").join(format!("{id}.png")));
    let _ = fs::remove_file(root.join("thumbs").join(format!("{id}.jpg")));
}

/// Copies the chosen files into the library. The hashing, decoding and
/// thumbnailing run off the UI thread and report their progress, and a cancel
/// stops the batch between files; only the rows are written here.
#[tauri::command]
async fn import_paths(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
    allow_duplicates: Option<bool>,
) -> Result<ImportReport, String> {
    if paths.is_empty() {
        return Ok(ImportReport::default());
    }
    let known = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        KnownIndex::build(db::known_files(&conn)?)
    };
    let root = state.root.clone();
    let cancel = state.cancel_import.clone();
    cancel.store(false, Ordering::SeqCst);

    let batch = tauri::async_runtime::spawn_blocking(move || {
        prepare_batch(
            app,
            root,
            paths,
            known,
            allow_duplicates.unwrap_or(false),
            cancel,
        )
    })
    .await
    .map_err(|e| e.to_string())?;

    let mut report = ImportReport {
        duplicates: batch.duplicates,
        errors: batch.errors,
        cancelled: batch.cancelled,
        ..ImportReport::default()
    };
    if batch.prepared.is_empty() {
        return Ok(report);
    }

    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    for item in batch.prepared {
        let result = db::insert(
            &conn,
            &db::NewSticker {
                id: &item.id,
                name: &item.name,
                file_name: &item.file_name,
                ext: &item.ext,
                kind: item.probe.kind,
                width_px: item.probe.width_px,
                height_px: item.probe.height_px,
                width_mm: item.probe.width_mm,
                height_mm: item.probe.height_mm,
                dpi: item.probe.dpi,
                has_alpha: item.probe.has_alpha,
                size_bytes: item.size_bytes,
                hash: &item.hash,
            },
        );
        match result {
            Ok(()) => report.imported_ids.push(item.id),
            Err(e) => {
                let dest = state.root.join("files").join(&item.file_name);
                remove_artwork(&state.root, &item.id, &dest);
                report.errors.push(ImportFailure {
                    path: item.source,
                    message: format!("No se pudo guardar en la biblioteca: {e}"),
                });
            }
        }
    }
    Ok(report)
}

/// Asks the running import to stop after the file it is working on.
#[tauri::command]
fn cancel_import(state: State<'_, AppState>) {
    state.cancel_import.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn list_stickers(
    state: State<'_, AppState>,
    query: Option<String>,
    tags: Option<Vec<String>>,
    sort: Option<String>,
) -> Result<Vec<db::Sticker>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::list(
        &conn,
        &state.root,
        query.as_deref().unwrap_or(""),
        tags.as_deref().unwrap_or(&[]),
        sort.as_deref().unwrap_or("recent"),
    )
}

#[tauri::command]
fn list_tags(state: State<'_, AppState>) -> Result<Vec<db::TagCount>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::all_tags(&conn)
}

#[tauri::command]
fn list_series(state: State<'_, AppState>) -> Result<Vec<db::FacetCount>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::series_counts(&conn)
}

#[tauri::command]
fn list_tipos(state: State<'_, AppState>) -> Result<Vec<db::FacetCount>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::tipo_counts(&conn)
}

/// Manual edit of the pair: the panel's two fields, not the AI classifier.
#[tauri::command]
fn set_sticker_classification(
    state: State<'_, AppState>,
    id: String,
    serie: String,
    tipo: String,
) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::set_classification(&conn, &id, &serie, &tipo)
}

/// Bulk edit from the selection bar: each field is optional, so setting the
/// type of 30 stickers leaves their series alone.
#[tauri::command]
fn set_stickers_classification(
    state: State<'_, AppState>,
    ids: Vec<String>,
    serie: Option<String>,
    tipo: Option<String>,
) -> Result<usize, String> {
    let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::set_classifications(&mut conn, &ids, serie.as_deref(), tipo.as_deref())
}

/// Folds several series into one name. A rename is the same operation with a
/// single source, so there is only one command to keep right.
#[tauri::command]
fn merge_series(
    state: State<'_, AppState>,
    from: Vec<String>,
    into: String,
) -> Result<usize, String> {
    let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::merge_series(&mut conn, &from, &into)
}

/// Writes the whole library into one `.zip`: the artwork plus a manifest with
/// every column and the tags, so another machine can import it as it was.
#[tauri::command]
async fn export_library(
    state: State<'_, AppState>,
    destination: String,
) -> Result<String, String> {
    let root = state.root.clone();
    let stickers = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::list(&conn, &root, "", &[], "recent")?
    };
    let target = PathBuf::from(destination);
    tauri::async_runtime::spawn_blocking(move || {
        archive::export(&root, &stickers, &target).map(|path| path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Reads an archive's manifest and says which stickers are already here, so the
/// window can ask what to do with each one before anything is written.
#[tauri::command]
async fn inspect_library_archive(
    state: State<'_, AppState>,
    path: String,
) -> Result<archive::Peek, String> {
    let existing = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::id_names(&conn)?
    };
    let file = PathBuf::from(path);
    tauri::async_runtime::spawn_blocking(move || archive::peek(&file, &existing))
        .await
        .map_err(|e| e.to_string())?
}

/// Imports an archive applying the chosen conflict decisions. The artwork is
/// copied and thumbnailed off the UI thread; only the rows are written here.
#[tauri::command]
async fn import_library_archive(
    state: State<'_, AppState>,
    path: String,
    decisions: Vec<archive::Decision>,
) -> Result<archive::ImportReport, String> {
    let root = state.root.clone();
    let existing = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::id_names(&conn)?
    };
    let file = PathBuf::from(&path);
    let planned = tauri::async_runtime::spawn_blocking({
        let file = file.clone();
        move || archive::plan(&file, &decisions, &existing)
    })
    .await
    .map_err(|e| e.to_string())??;

    let mut report = archive::ImportReport {
        imported: 0,
        replaced: 0,
        duplicated: 0,
        skipped: planned.skipped,
        failures: Vec::new(),
    };
    if planned.plans.is_empty() {
        return Ok(report);
    }

    let handoff = root.clone();
    let outcomes = tauri::async_runtime::spawn_blocking(move || {
        archive::extract(&handoff, &file, planned.plans)
    })
    .await
    .map_err(|e| e.to_string())??;

    let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
    for outcome in outcomes {
        let name = outcome.plan.sticker.name.clone();
        if let Some(message) = outcome.error.clone() {
            report.failures.push(archive::Failure { name, message });
            continue;
        }
        let duplicated = outcome.plan.sticker.id != outcome.plan.id;
        let replaced = outcome.plan.replace;
        match archive::store(&mut conn, &root, &outcome) {
            Ok(()) if replaced => report.replaced += 1,
            Ok(()) if duplicated => report.duplicated += 1,
            Ok(()) => report.imported += 1,
            Err(message) => report.failures.push(archive::Failure { name, message }),
        }
    }
    Ok(report)
}

#[tauri::command]
fn update_sticker(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    width_mm: Option<f64>,
    height_mm: Option<f64>,
) -> Result<(), String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::update_meta(
        &conn,
        &id,
        name.as_deref(),
        width_mm,
        height_mm,
    )
}

#[tauri::command]
fn set_sticker_tags(
    state: State<'_, AppState>,
    id: String,
    tags: Vec<String>,
) -> Result<Vec<String>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::set_tags(&conn, &id, &tags)
}

#[tauri::command]
fn ai_status(state: State<'_, AppState>) -> Result<ai::AiStatus, String> {
    Ok(ai::status(&state.root))
}

// Keys only travel one way: the webview never gets to read them back.
#[tauri::command]
fn ai_add_key(
    state: State<'_, AppState>,
    name: String,
    key: String,
) -> Result<ai::AiStatus, String> {
    ai::add_key(&state.root, &name, &key)
}

#[tauri::command]
fn ai_update_key(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    key: Option<String>,
) -> Result<ai::AiStatus, String> {
    ai::update_key(&state.root, &id, name.as_deref(), key.as_deref())
}

#[tauri::command]
fn ai_remove_key(state: State<'_, AppState>, id: String) -> Result<ai::AiStatus, String> {
    ai::remove_key(&state.root, &id)
}

#[tauri::command]
fn ai_reorder_keys(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<ai::AiStatus, String> {
    ai::reorder_keys(&state.root, &ids)
}

/// Saves either model in `ai.json`; an empty name restores its default.
#[tauri::command]
fn ai_set_models(
    state: State<'_, AppState>,
    model: Option<String>,
    text_model: Option<String>,
) -> Result<ai::AiStatus, String> {
    ai::set_models(&state.root, model.as_deref(), text_model.as_deref())
}

/// Names and tags the given stickers from their thumbnails. The caller decides
/// the ids, so the same command serves both the bulk run and one sticker.
/// `fresh` skips the cache: redoing one sticker on purpose always asks again,
/// while a batch reuses the answers its files already have.
#[tauri::command]
async fn ai_describe(
    state: State<'_, AppState>,
    ids: Vec<String>,
    fresh: Option<bool>,
) -> Result<ai::Report, String> {
    let Some((keys, model, _)) = ai::load(&state.root) else {
        return Err("Añade al menos una clave de Groq en «Ajustes».".to_string());
    };

    let mut sources = Vec::new();
    {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        for id in &ids {
            if let Some(source) = db::ai_source(&conn, &state.root, id)? {
                sources.push(source);
            }
        }
    }
    if sources.is_empty() {
        return Err("No hay stickers que actualizar".into());
    }

    let client = ai::client()?;
    let mut updated = Vec::new();
    let mut failures = Vec::new();
    let mut cached = 0usize;

    let use_cache = !fresh.unwrap_or(false);
    for source in sources {
        // The very same artwork already answered once: replay it for free.
        if use_cache && !source.hash.is_empty() {
            let kept = {
                let conn = state.conn.lock().map_err(|e| e.to_string())?;
                db::cached_answer(&conn, &model, &source.hash)?
            };
            if let Some(raw) = kept {
                if let Ok(answer) = ai::answer_from(&raw) {
                    let saved = {
                        let conn = state.conn.lock().map_err(|e| e.to_string())?;
                        save_answer(&conn, &source.id, &answer)
                    };
                    match saved {
                        Ok(()) => {
                            updated.push(source.id);
                            cached += 1;
                        }
                        Err(message) => failures.push(ai::Failure {
                            id: source.id,
                            message,
                        }),
                    }
                    continue;
                }
            }
        }

        let image = match ai::prepare(&source) {
            Ok(image) => image,
            Err(message) => {
                failures.push(ai::Failure {
                    id: source.id,
                    message,
                });
                continue;
            }
        };
        let chat = ai::Chat {
            model: &model,
            system: ai::SYSTEM,
            content: ai::vision_content(&image),
            max_tokens: 300,
            json_mode: true,
        };
        let outcome = ask_with_keys(&state, &client, &keys, &chat).await;
        match outcome {
            Ok(raw) => {
                let answer = match ai::answer_from(&raw) {
                    Ok(answer) => answer,
                    Err(message) => {
                        failures.push(ai::Failure {
                            id: source.id,
                            message,
                        });
                        continue;
                    }
                };
                let saved = {
                    let conn = state.conn.lock().map_err(|e| e.to_string())?;
                    let saved = save_answer(&conn, &source.id, &answer);
                    if saved.is_ok() {
                        // A cache miss here is a missed saving, never a failure.
                        let _ = db::cache_answer(&conn, &model, &source.hash, &raw);
                    }
                    saved
                };
                match saved {
                    Ok(_) => updated.push(source.id),
                    Err(message) => failures.push(ai::Failure {
                        id: source.id,
                        message,
                    }),
                }
            }
            Err(message) => failures.push(ai::Failure {
                id: source.id,
                message,
            }),
        }
    }

    Ok(ai::Report {
        updated,
        failures,
        cached,
    })
}

/// Writes one vision answer on its sticker: the name, series, type, tags and
/// printed text, all at once.
fn save_answer(conn: &Connection, id: &str, answer: &ai::Answer) -> Result<(), String> {
    db::apply_ai(
        conn,
        id,
        &answer.name,
        &answer.serie,
        &answer.tipo,
        &answer.tags,
        &answer.texto,
    )
    .map(|_| ())
}

/// Progress of the text pass: one event per batch of stickers, so the panel can
/// show a bar while the series and types are being filled.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClassifyProgress {
    done: usize,
    total: usize,
}

/// Fills the series and the type of every sticker that has not been classified
/// yet, reading only its name and tags: the artwork is never sent again, and
/// neither the name nor the tags are written.
#[tauri::command]
async fn ai_classify(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<ai::Report, String> {
    let Some((keys, _, text_model)) = ai::load(&state.root) else {
        return Err("Añade al menos una clave de Groq en «Ajustes».".to_string());
    };

    let (queue, mut series) = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        (db::classify_queue(&conn)?, db::known_series(&conn)?)
    };
    let mut updated = Vec::new();
    let mut failures = Vec::new();
    if queue.is_empty() {
        return Ok(ai::Report {
            updated,
            failures,
            cached: 0,
        });
    }

    let client = ai::client()?;
    let total = queue.len();
    // Announced at the start of every batch: the panel shows how far the pass
    // has got even when a batch is answered with an error.
    for (index, chunk) in queue.chunks(ai::CLASSIFY_BATCH).enumerate() {
        let _ = app.emit(
            "ai:classify-progress",
            ClassifyProgress {
                done: (index * ai::CLASSIFY_BATCH).min(total),
                total,
            },
        );
        let inputs: Vec<ai::ClassifyInput> = chunk
            .iter()
            .map(|item| ai::ClassifyInput {
                id: item.id.clone(),
                name: item.name.clone(),
                tags: item.tags.clone(),
            })
            .collect();
        let wanted: Vec<String> = inputs.iter().map(|item| item.id.clone()).collect();
        let chat = ai::Chat {
            model: &text_model,
            system: ai::CLASSIFY_SYSTEM,
            content: ai::classify_content(&series, &inputs),
            max_tokens: ai::CLASSIFY_MAX_TOKENS,
            json_mode: true,
        };

        let raw = match ask_with_keys(&state, &client, &keys, &chat).await {
            Ok(raw) => raw,
            Err(message) => {
                failures.push(ai::Failure {
                    id: String::new(),
                    message,
                });
                continue;
            }
        };
        let items = match ai::parse_classifications(&raw, &wanted) {
            Ok(items) => items,
            Err(message) => {
                failures.push(ai::Failure {
                    id: String::new(),
                    message,
                });
                continue;
            }
        };
        if items.is_empty() {
            failures.push(ai::Failure {
                id: String::new(),
                message: "La IA no clasificó ninguno de estos stickers".into(),
            });
            continue;
        }

        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        for item in items {
            match db::set_classification(&conn, &item.id, &item.serie, &item.tipo) {
                Ok(_) => {
                    // The next batches see the series this one just used.
                    if !item.serie.is_empty()
                        && !series.iter().any(|known| known.eq_ignore_ascii_case(&item.serie))
                    {
                        series.push(item.serie.clone());
                    }
                    updated.push(item.id);
                }
                Err(message) => failures.push(ai::Failure {
                    id: item.id,
                    message,
                }),
            }
        }
    }

    let _ = app.emit("ai:classify-progress", ClassifyProgress { done: total, total });

    Ok(ai::Report {
        updated,
        failures,
        cached: 0,
    })
}

/// One text-only request with the saved text model: no image, no artwork.
async fn ask_text(
    state: &State<'_, AppState>,
    system: &str,
    content: serde_json::Value,
) -> Result<String, String> {
    let Some((keys, _, text_model)) = ai::load(&state.root) else {
        return Err("Añade al menos una clave de Groq en «Ajustes».".to_string());
    };
    let client = ai::client()?;
    let chat = ai::Chat {
        model: &text_model,
        system,
        content,
        max_tokens: ai::SUGGEST_MAX_TOKENS,
        // The strict mode is what Groq rejects on these long lists; the parser
        // accepts the plain answer, fences included.
        json_mode: false,
    };
    ask_with_keys(state, &client, &keys, &chat).await
}

/// Reads the tag vocabulary and asks the text model which spellings are the same
/// word. Writes nothing: the panel shows the groups and the user applies them.
#[tauri::command]
async fn ai_normalize_tags(state: State<'_, AppState>) -> Result<Vec<ai::MergeGroup>, String> {
    let tags = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::all_tags(&conn)?
    };
    let names: Vec<String> = tags.into_iter().map(|tag| tag.tag).collect();
    if names.len() < 2 {
        return Ok(Vec::new());
    }
    let raw = ask_text(&state, ai::TAGS_SYSTEM, ai::tags_content(&names)).await?;
    ai::parse_merge_groups(&raw, &names)
}

/// Same for the series in use. Writes nothing: `merge_series` moves the stickers.
#[tauri::command]
async fn ai_series_suggestions(state: State<'_, AppState>) -> Result<Vec<ai::MergeGroup>, String> {
    let series = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::known_series(&conn)?
    };
    if series.len() < 2 {
        return Ok(Vec::new());
    }
    let raw = ask_text(&state, ai::SERIES_SYSTEM, ai::series_content(&series)).await?;
    ai::parse_merge_groups(&raw, &series)
}

/// Folds several spellings of the same tag into one, keeping each sticker's
/// tags unique.
#[tauri::command]
fn merge_tags(state: State<'_, AppState>, from: Vec<String>, into: String) -> Result<usize, String> {
    let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::merge_tags(&mut conn, &from, &into)
}

/// One request per key, starting where the previous sticker left off, and
/// skipping the keys Groq has just throttled so no request is wasted on a
/// key that is known to be busy.
async fn ask_with_keys(
    state: &State<'_, AppState>,
    client: &reqwest::Client,
    keys: &[ai::StoredKey],
    chat: &ai::Chat<'_>,
) -> Result<String, String> {
    let start = {
        let mut cursor = state.ai_cursor.lock().map_err(|e| e.to_string())?;
        let start = *cursor % keys.len();
        *cursor = (start + 1) % keys.len();
        start
    };

    let now = Instant::now();
    let cooling = state
        .ai_cooldowns
        .lock()
        .map(|map| map.clone())
        .unwrap_or_default();

    let mut ready = Vec::new();
    let mut soonest: Option<(Instant, usize)> = None;
    for offset in 0..keys.len() {
        let index = (start + offset) % keys.len();
        match cooling.get(&keys[index].id) {
            Some(until) if *until > now => {
                if soonest.map_or(true, |(best, _)| *until < best) {
                    soonest = Some((*until, index));
                }
            }
            _ => ready.push(index),
        }
    }

    // Every key is cooling down: wait for the first one to free up.
    if ready.is_empty() {
        if let Some((until, index)) = soonest {
            tokio::time::sleep(until.saturating_duration_since(now) + Duration::from_millis(250))
                .await;
            ready.push(index);
        }
    }

    let mut waits: Vec<(f64, usize)> = Vec::new();
    let mut problems = Vec::new();

    for index in ready {
        let key = &keys[index];
        match ai::complete(client, key, chat).await {
            Ok(raw) => {
                clear_cooldown(state, &key.id);
                return Ok(raw);
            }
            Err(ai::CallError::Throttled(wait)) => {
                set_cooldown(state, &key.id, wait);
                waits.push((wait, index));
            }
            Err(ai::CallError::Key(message)) => {
                problems.push(format!("{}: {message}", key.name))
            }
            Err(ai::CallError::Other(message)) => return Err(message),
        }
    }

    // Every key was busy: wait for the shortest limit and try that one again.
    if problems.is_empty() {
        if let Some((wait, index)) = waits.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0)) {
            tokio::time::sleep(Duration::from_secs_f64(wait.min(60.0) + 0.3)).await;
            match ai::complete(client, &keys[index], chat).await {
                Ok(raw) => {
                    clear_cooldown(state, &keys[index].id);
                    return Ok(raw);
                }
                Err(ai::CallError::Key(message)) => {
                    problems.push(format!("{}: {message}", keys[index].name))
                }
                Err(ai::CallError::Throttled(_)) => {
                    return Err(
                        "Groq sigue limitando las peticiones; espera un minuto y continúa".into()
                    )
                }
                Err(ai::CallError::Other(message)) => return Err(message),
            }
        }
    }

    if !problems.is_empty() {
        return Err(problems.join(" · "));
    }
    Err("No se pudo consultar la IA".into())
}

fn set_cooldown(state: &State<'_, AppState>, id: &str, seconds: f64) {
    if let Ok(mut map) = state.ai_cooldowns.lock() {
        map.insert(id.to_string(), Instant::now() + Duration::from_secs_f64(seconds.max(1.0)));
    }
}

fn clear_cooldown(state: &State<'_, AppState>, id: &str) {
    if let Ok(mut map) = state.ai_cooldowns.lock() {
        map.remove(id);
    }
}

/// Checks one saved key with a single-token request, so the panel can show
/// whether it answers, is throttled or is rejected.
#[tauri::command]
async fn ai_test_key(state: State<'_, AppState>, id: String) -> Result<ai::KeyCheck, String> {
    let Some((keys, model, _)) = ai::load(&state.root) else {
        return Err("Añade al menos una clave de Groq.".into());
    };
    let key = keys
        .into_iter()
        .find(|key| key.id == id)
        .ok_or_else(|| "Esa clave ya no existe".to_string())?;

    let check = ai::probe_key(&ai::client()?, &key, &model).await;
    match check.status.as_str() {
        "limited" => set_cooldown(&state, &id, check.wait),
        "ok" => clear_cooldown(&state, &id),
        _ => {}
    }
    Ok(check)
}

#[tauri::command]
fn delete_stickers(state: State<'_, AppState>, ids: Vec<String>) -> Result<usize, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    let mut removed = 0usize;
    for id in ids {
        if let Some(file_name) = db::remove(&conn, &id)? {
            let _ = fs::remove_file(state.root.join("files").join(file_name));
            let _ = fs::remove_file(state.root.join("thumbs").join(format!("{id}.png")));
            let _ = fs::remove_file(state.root.join("thumbs").join(format!("{id}.jpg")));
            removed += 1;
        }
    }
    Ok(removed)
}

#[tauri::command]
fn library_info(state: State<'_, AppState>) -> Result<LibraryInfo, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    let (count, bytes) = db::totals(&conn)?;
    Ok(LibraryInfo {
        root: state.root.to_string_lossy().to_string(),
        count,
        bytes,
    })
}

/// How many stored images are compressed before the rows are written and the
/// window is told how far the pass has got.
const OPTIMIZE_CHUNK: usize = 20;

/// Progress of the storage pass: one event per chunk of files.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct OptimizeProgress {
    done: usize,
    total: usize,
}

/// One pass over the whole library, behind one button. Each file gets the rule
/// its format needs: PNGs (and any SVG left from an older library) go through
/// oxipng losslessly, and a large PNG that oxipng cannot shrink is re-encoded
/// as WebP (transparent) or JPEG (opaque); JPEG and WebP photos are re-encoded
/// with loss at the same quality. Files are processed off the UI thread, a few
/// at a time, and each chunk is written before the next one starts, so an
/// interrupted pass resumes where it stopped instead of starting over.
#[tauri::command]
async fn optimize_library(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<optimize::SweepReport, String> {
    let rows = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::artwork_rows(&conn)?
    };
    if rows.is_empty() {
        return Ok(optimize::SweepReport::default());
    }
    let files = state.root.join("files");
    let thumbs = state.root.join("thumbs");
    // Stored PNG/SVG artwork first; the lossy photo pass then owns JPEG/WebP.
    let (artwork, photos): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|row| matches!(row.ext.to_ascii_lowercase().as_str(), "png" | "svg"));
    let total = artwork.len() + photos.len();
    let mut report = optimize::SweepReport::default();

    let mut remaining = artwork.into_iter();
    loop {
        let chunk: Vec<db::ArtworkRow> = remaining.by_ref().take(OPTIMIZE_CHUNK).collect();
        if chunk.is_empty() {
            break;
        }
        let (files, thumbs) = (files.clone(), thumbs.clone());
        let made =
            tauri::async_runtime::spawn_blocking(move || optimize::sweep(&files, &thumbs, chunk))
                .await
                .map_err(|e| e.to_string())?;
        if !made.updates.is_empty() {
            let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
            db::apply_artwork(&mut conn, &made.updates)?;
        }
        report.checked += made.report.checked;
        report.converted += made.report.converted;
        report.compressed += made.report.compressed;
        report.lossy += made.report.lossy;
        report.skipped += made.report.skipped;
        report.bytes_before += made.report.bytes_before;
        report.bytes_after += made.report.bytes_after;
        report.failures.extend(made.report.failures);
        let _ = app.emit(
            "optimize:progress",
            OptimizeProgress {
                done: report.checked,
                total,
            },
        );
    }

    let mut remaining = photos.into_iter();
    loop {
        let chunk: Vec<db::ArtworkRow> = remaining.by_ref().take(OPTIMIZE_CHUNK).collect();
        if chunk.is_empty() {
            break;
        }
        let files = files.clone();
        let made = tauri::async_runtime::spawn_blocking(move || optimize::sweep_photos(&files, chunk))
            .await
            .map_err(|e| e.to_string())?;
        if !made.updates.is_empty() {
            let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
            db::apply_artwork(&mut conn, &made.updates)?;
        }
        report.checked += made.report.checked;
        report.lossy += made.report.lossy;
        report.compressed += made.report.compressed;
        report.skipped += made.report.skipped;
        report.bytes_before += made.report.bytes_before;
        report.bytes_after += made.report.bytes_after;
        report.failures.extend(made.report.failures);
        let _ = app.emit(
            "optimize:progress",
            OptimizeProgress {
                done: report.checked,
                total,
            },
        );
    }
    Ok(report)
}

/// Reads the density of every raster sticker again, for the artwork imported
/// before the app understood that a file can declare its own DPI. The files are
/// read off the UI thread and the rows are written in one transaction.
#[tauri::command]
async fn recalc_dpi(state: State<'_, AppState>) -> Result<db::DpiReport, String> {
    let rows = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::density_rows(&conn)?
    };
    if rows.is_empty() {
        return Ok(db::DpiReport::default());
    }
    let files = state.root.join("files");
    let plan = tauri::async_runtime::spawn_blocking(move || db::plan_densities(rows, &files))
        .await
        .map_err(|e| e.to_string())?;
    if !plan.fixes.is_empty() {
        let mut conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::apply_densities(&mut conn, &plan.fixes)?;
    }
    Ok(plan.report)
}

#[tauri::command]
async fn sticker_contour(
    path: String,
    width_mm: f64,
    height_mm: f64,
    padding_mm: f64,
) -> Result<Vec<Vec<(f64, f64)>>, String> {
    // Tracing costs ~12 ms per size: keep it off the UI thread.
    tauri::async_runtime::spawn_blocking(move || {
        let shape = contour::shape_from_file(&PathBuf::from(path), width_mm, height_mm, padding_mm)?;
        Ok(shape.contours)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ids of the stickers whose cut line is their own rectangle: opaque artwork,
/// photos, or ink that runs to all four edges. The library asks once for the
/// «rectangular border» filter, and the thumbnails keep the answer quick.
#[tauri::command]
async fn rectangular_stickers(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    // Already decided rows are only read; the rest are the artwork that
    // arrived (or was replaced) after the last scan.
    let (known, pending) = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        (
            db::rectangular(&conn)?,
            db::rect_pending(&conn, &state.root)?,
        )
    };

    let decided: Vec<(String, Option<bool>)> = if pending.is_empty() {
        Vec::new()
    } else {
        tauri::async_runtime::spawn_blocking(move || {
            let threads = std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(4)
                .min(8)
                .min(pending.len().max(1));
            let chunk = pending.len().div_ceil(threads);
            let mut decided: Vec<(String, Option<bool>)> = Vec::new();
            std::thread::scope(|scope| {
                let handles: Vec<_> = pending
                    .chunks(chunk)
                    .map(|part| {
                        scope.spawn(move || {
                            part.iter()
                                .map(|(id, path)| {
                                    // A file that cannot be read stays open
                                    // for the next scan instead of being
                                    // remembered as «not a rectangle».
                                    (id.clone(), contour::is_rectangular(Path::new(path)).ok())
                                })
                                .collect::<Vec<(String, Option<bool>)>>()
                        })
                    })
                    .collect();
                for handle in handles {
                    if let Ok(part) = handle.join() {
                        decided.extend(part);
                    }
                }
            });
            decided
        })
        .await
        .map_err(|e| e.to_string())?
    };

    let mut ids = known;
    if !decided.is_empty() {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::set_rect(&conn, &decided)?;
        ids.extend(decided.into_iter().filter_map(|(id, rect)| {
            if rect == Some(true) {
                Some(id)
            } else {
                None
            }
        }));
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// Forgets every «rectangular border» decision, for artwork that changed
/// outside the app or for a retuned outline check. The next scan decides the
/// whole library again.
#[tauri::command]
async fn reset_rectangular(state: State<'_, AppState>) -> Result<usize, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::reset_rect(&conn)
}

/// Fits the whole sheet with each sticker's real silhouette. Tracing and
/// placing are heavy, so both run off the UI thread.
#[tauri::command]
async fn nest_sheet(
    copies: Vec<nest::NestCopy>,
    settings: nest::NestSettings,
) -> Result<nest::NestResult, String> {
    tauri::async_runtime::spawn_blocking(move || nest::nest(&copies, &settings))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfExportItem {
    path: String,
    /// The sticker's name, so a missing file is reported by name.
    #[serde(default)]
    name: String,
    /// Background of this copy: absent follows the sheet, "" means none.
    #[serde(default)]
    bg: Option<String>,
    x_mm: f64,
    y_mm: f64,
    rotation: f64,
    art_x_mm: f64,
    art_y_mm: f64,
    art_w_mm: f64,
    art_h_mm: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfExportPage {
    width_mm: f64,
    height_mm: f64,
    items: Vec<PdfExportItem>,
}

#[tauri::command]
async fn export_sheet_pdf(
    path: String,
    pages: Vec<PdfExportPage>,
    cut_lines: bool,
    outline_width_mm: f64,
    outline_padding_mm: f64,
    outline_color: Option<String>,
    sticker_bg: Option<String>,
) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("Falta la ruta de destino del PDF".into());
    }
    if pages.is_empty() {
        return Err("No hay copias colocadas para exportar".into());
    }

    let specs = sheet_specs(pages);
    let outline = sheet_outline(
        cut_lines,
        outline_width_mm,
        outline_padding_mm,
        outline_color,
        sticker_bg,
    );
    // Encoding pages at 300 dpi takes seconds on a full sheet: keep it off the
    // UI thread, as the import and the nesting already do.
    let dest = PathBuf::from(&path);
    tauri::async_runtime::spawn_blocking(move || {
        pdf::export(&dest, &specs, outline.as_ref())?;
        Ok(dest.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The same sheet as an editable SVG, one file per page. The layout, the cut
/// lines and the sticker background are the ones the PDF gets.
#[tauri::command]
async fn export_sheet_svg(
    path: String,
    pages: Vec<PdfExportPage>,
    cut_lines: bool,
    outline_width_mm: f64,
    outline_padding_mm: f64,
    outline_color: Option<String>,
    sticker_bg: Option<String>,
) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("Falta la ruta de destino del SVG".into());
    }
    if pages.is_empty() {
        return Err("No hay copias colocadas para exportar".into());
    }

    let specs = sheet_specs(pages);
    let outline = sheet_outline(
        cut_lines,
        outline_width_mm,
        outline_padding_mm,
        outline_color,
        sticker_bg,
    );
    let dest = PathBuf::from(&path);
    tauri::async_runtime::spawn_blocking(move || {
        let written = pdf::export_svg(&dest, &specs, outline.as_ref())?;
        Ok(written
            .first()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn sheet_specs(pages: Vec<PdfExportPage>) -> Vec<pdf::PageSpec> {
    pages
        .into_iter()
        .map(|page| pdf::PageSpec {
            width_mm: page.width_mm,
            height_mm: page.height_mm,
            items: page
                .items
                .into_iter()
                .map(|item| pdf::Item {
                    path: PathBuf::from(item.path),
                    name: item.name,
                    bg: item.bg.map(|raw| pdf::color_from_hex(&raw)),
                    x_mm: item.x_mm,
                    y_mm: item.y_mm,
                    rotation: item.rotation,
                    art_x_mm: item.art_x_mm,
                    art_y_mm: item.art_y_mm,
                    art_w_mm: item.art_w_mm,
                    art_h_mm: item.art_h_mm,
                })
                .collect(),
        })
        .collect()
}

/// Which artwork files of a sheet are no longer on disk. The sheet stores the
/// path each sticker had when it was saved: compressing the images (PNG to
/// WebP), deleting a sticker or moving the library leaves those paths pointing
/// nowhere, so the export asks first and names them instead of failing.
#[tauri::command]
fn check_sheet_artwork(paths: Vec<String>) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| !Path::new(path).is_file())
        .collect()
}

fn sheet_outline(
    cut_lines: bool,
    width_mm: f64,
    padding_mm: f64,
    color: Option<String>,
    sticker_bg: Option<String>,
) -> Option<pdf::Outline> {
    cut_lines.then(|| pdf::Outline {
        width_mm: width_mm.clamp(0.05, 5.0),
        padding_mm: padding_mm.clamp(0.0, 30.0),
        // Black is the default the sheet ships with; an unreadable value
        // falls back to it instead of dropping the border.
        color: color
            .as_deref()
            .and_then(pdf::color_from_hex)
            .unwrap_or([0.0, 0.0, 0.0]),
        fill: sticker_bg.as_deref().and_then(pdf::color_from_hex),
    })
}

/// Copies a sticker's original file where the user asked for it, so a right click
/// hands over the print-quality artwork and never the small preview.
#[tauri::command]
async fn save_artwork(source: String, destination: String) -> Result<String, String> {
    if source.trim().is_empty() || destination.trim().is_empty() {
        return Err("Faltan el sticker o la ruta de destino".into());
    }
    let from = PathBuf::from(&source);
    let to = PathBuf::from(&destination);
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("No se pudo preparar el destino: {e}"))?;
        }
        fs::copy(&from, &to).map_err(|e| format!("No se pudo guardar el sticker: {e}"))?;
        Ok(to.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Writes the sheet as one `.sns` file (a ZIP holding the artwork and
/// `hoja.json`), so it can be reopened and printed later instead of a PDF.
#[tauri::command]
fn save_sheet_project(
    destination: String,
    settings: project::ProjectSettings,
    copies: Vec<project::SaveCopy>,
) -> Result<String, String> {
    if destination.trim().is_empty() {
        return Err("Falta el nombre del archivo de la hoja".into());
    }
    project::save(PathBuf::from(&destination).as_path(), settings, copies)
        .map(|sheet| sheet.to_string_lossy().to_string())
}

/// Reopens a saved sheet from its `.sns` file. The archive is unpacked inside
/// the app cache, and that folder is added to the asset protocol scope so the
/// previews can be loaded from the webview.
#[tauri::command]
fn open_sheet_project(
    app: tauri::AppHandle,
    path: String,
) -> Result<project::OpenedProject, String> {
    let cache = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("No se pudo preparar la caché de la app: {e}"))?
        .join("projects");
    fs::create_dir_all(&cache)
        .map_err(|e| format!("No se pudo preparar la caché de la app: {e}"))?;
    let opened = project::open(PathBuf::from(&path).as_path(), &cache)?;
    app.asset_protocol_scope()
        .allow_directory(PathBuf::from(&opened.folder), true)
        .map_err(|e| format!("No se pudo leer la hoja guardada: {e}"))?;
    Ok(opened)
}

/// Sheets live in the library database, so they reopen without a file to keep
/// track of. The manifest is the same JSON a `.sns` carries.
#[tauri::command]
fn list_saved_sheets(state: State<'_, AppState>) -> Result<Vec<db::SavedSheet>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::list_sheets(&conn)
}

#[tauri::command]
fn save_saved_sheet(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    payload: String,
) -> Result<db::SavedSheet, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::save_sheet(&conn, id.as_deref(), &name, &payload)
}

#[tauri::command]
fn open_saved_sheet(state: State<'_, AppState>, id: String) -> Result<String, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::open_sheet(&conn, &id)
}

#[tauri::command]
fn rename_saved_sheet(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<db::SavedSheet, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::rename_sheet(&conn, &id, &name)
}

#[tauri::command]
fn delete_saved_sheet(state: State<'_, AppState>, id: String) -> Result<usize, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    db::delete_sheet(&conn, &id)
}

/// The sheet settings saved under a name, so a tuned layout is reused instead
/// of typing paper, margins, colours and area again for every new sheet.
#[tauri::command]
fn list_sheet_templates(state: State<'_, AppState>) -> Result<Vec<templates::TemplateInfo>, String> {
    templates::list(&state.root)
}

/// Saves the settings of the sheet under a name; an existing id is overwritten
/// and keeps that name.
#[tauri::command]
fn save_sheet_template(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    settings: String,
) -> Result<templates::TemplateInfo, String> {
    let parsed: serde_json::Value = serde_json::from_str(&settings)
        .map_err(|e| format!("No se pudieron leer los ajustes de la hoja: {e}"))?;
    templates::save(&state.root, id.as_deref(), &name, parsed)
}

#[tauri::command]
fn open_sheet_template(state: State<'_, AppState>, id: String) -> Result<String, String> {
    let settings = templates::open(&state.root, &id)?;
    serde_json::to_string(&settings).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_sheet_template(state: State<'_, AppState>, id: String) -> Result<usize, String> {
    templates::delete(&state.root, &id)
}

/// Settings of the static site published on Cloudflare Pages: the form the
/// card shows, without the token travelling back to the webview.
#[tauri::command]
fn publish_status(state: State<'_, AppState>) -> Result<publish::Status, String> {
    Ok(publish::status(&state.root))
}

#[tauri::command]
fn publish_save(
    state: State<'_, AppState>,
    settings: publish::Input,
) -> Result<publish::Status, String> {
    publish::configure(&state.root, settings)
}

/// Opens Cloudflare inside the app, on the token page with the two needed
/// permissions already marked.
#[tauri::command]
async fn publish_open_cloudflare(app: tauri::AppHandle) -> Result<(), String> {
    // On Windows, building a webview window from a synchronous command
    // deadlocks and leaves it blank: build it on a worker thread.
    tauri::async_runtime::spawn_blocking(move || publish::open_cloudflare(&app))
        .await
        .map_err(|e| format!("No se pudo abrir la ventana de Cloudflare: {e}"))?
}

/// Saves the token captured from that window and fills the Account ID with the
/// account the token belongs to.
#[tauri::command]
async fn publish_connect(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    token: String,
) -> Result<publish::Status, String> {
    let root = state.root.clone();
    publish::connect(&root, &token, Some(&app)).await
}

/// The domains (zones) of the account, for the list in Settings.
#[tauri::command]
async fn publish_zones(state: State<'_, AppState>) -> Result<Vec<publish::Zone>, String> {
    let root = state.root.clone();
    publish::zones(&root).await
}

/// Builds the site from the library and uploads it to Cloudflare Pages.
#[tauri::command]
async fn publish_deploy(
    state: State<'_, AppState>,
) -> Result<publish::DeployReport, String> {
    let root = state.root.clone();
    let stickers = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::list(&conn, &root, "", &[], "recent")?
    };
    let mut store = publish::load(&root);
    publish::deploy(&root, &mut store, &stickers).await
}

/// Builds the site and serves it on a local port so the user can preview it.
#[tauri::command]
async fn publish_preview(state: State<'_, AppState>) -> Result<String, String> {
    let root = state.root.clone();
    let stickers = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        db::list(&conn, &root, "", &[], "recent")?
    };
    let store = publish::load(&root);
    tauri::async_runtime::spawn_blocking(move || publish::preview(&root, &store, &stickers))
        .await
        .map_err(|e| e.to_string())?
}

/// Adds the custom domain to the Pages project and explains the DNS record.
#[tauri::command]
async fn publish_domain(
    state: State<'_, AppState>,
    domain: String,
    zone_id: String,
) -> Result<publish::DomainReport, String> {
    let root = state.root.clone();
    let mut store = publish::load(&root);
    publish::set_domain(&root, &mut store, &domain, &zone_id).await
}

/// The custom domains the project already has, for the list in Settings.
#[tauri::command]
async fn publish_domains(state: State<'_, AppState>) -> Result<Vec<publish::Domain>, String> {
    let store = publish::load(&state.root);
    publish::domains(&store).await
}

/// Chooses one of those domains (or `pages.dev` with an empty name) as the
/// address the next deployment and the site links use.
#[tauri::command]
async fn publish_domain_use(
    state: State<'_, AppState>,
    domain: String,
) -> Result<publish::DomainReport, String> {
    let root = state.root.clone();
    let mut store = publish::load(&root);
    publish::use_domain(&root, &mut store, &domain).await
}

/// Re-checks the saved custom domain, so it starts being the site address as
/// soon as Cloudflare activates it, without publishing again.
#[tauri::command]
async fn publish_domain_check(
    state: State<'_, AppState>,
) -> Result<publish::DomainReport, String> {
    let root = state.root.clone();
    let mut store = publish::load(&root);
    publish::check_domain(&root, &mut store).await
}

/// Reads a group link built by the site: the stickers and how many of each.
#[tauri::command]
fn publish_order_link(
    state: State<'_, AppState>,
    text: String,
) -> Result<publish::OrderDraft, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    let stickers = db::list(&conn, &state.root, "", &[], "recent")?;
    publish::order_from(&stickers, &text)
}

#[tauri::command]
fn reveal_library(state: State<'_, AppState>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&state.root)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = &state;
    }
    Ok(())
}

/// Shows one sticker's file in Explorer with that file already picked, so the
/// original a right click points at is easy to find among the whole library.
#[tauri::command]
fn reveal_artwork(path: String) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("Falta el archivo del sticker".into());
    }
    let path = PathBuf::from(&path);
    if !path.exists() {
        return Err("Ese archivo ya no está en la biblioteca".into());
    }
    #[cfg(target_os = "windows")]
    {
        // `/select,` opens the folder with that file highlighted.
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let folder = path.parent().unwrap_or(Path::new("."));
        std::process::Command::new("xdg-open")
            .arg(folder)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Puts the sticker's own artwork on the clipboard as an image, at the size it
/// is printed, so it can be pasted into any editor instead of the preview.
#[tauri::command]
async fn copy_artwork(path: String) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("Falta el archivo del sticker".into());
    }
    let path = PathBuf::from(&path);
    if !path.exists() {
        return Err("Ese archivo ya no está en la biblioteca".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let (width, height, bytes) = pdf::clipboard_rgba(&path)?;
        let mut clipboard = arboard::Clipboard::new()
            .map_err(|e| format!("No se pudo abrir el portapapeles: {e}"))?;
        clipboard
            .set_image(arboard::ImageData {
                width,
                height,
                bytes: bytes.into(),
            })
            .map_err(|e| format!("No se pudo copiar el sticker: {e}"))?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(hash: &str, ext: &str, bytes: i64) -> db::KnownFile {
        db::KnownFile {
            hash: hash.to_string(),
            ext: ext.to_string(),
            size_bytes: bytes,
        }
    }

    #[test]
    fn a_repeat_is_found_by_hash_and_old_rows_by_size() {
        let index = KnownIndex::build(vec![known("abc", "png", 10), known("", "JPG", 20)]);

        assert!(index.holds("abc", "png|999"), "same bytes, other size key");
        // A row from before the hash existed: extension and byte size match.
        assert!(index.holds("otro", &legacy_key("jpg", 20)));
        assert!(!index.holds("desconocido", &legacy_key("png", 1)));
    }

    #[test]
    fn the_hash_tells_the_same_artwork_from_an_edit() {
        assert_eq!(importer::hash_bytes(b"uno"), importer::hash_bytes(b"uno"));
        assert_ne!(importer::hash_bytes(b"uno"), importer::hash_bytes(b"dos"));
        assert_eq!(importer::hash_bytes(b"uno").len(), 64);
    }

    /// Manual maintenance hook, never part of the suite: sweeps a library
    /// that already lives on disk. `#[ignore]` keeps it out of `cargo test`;
    /// run it as
    /// `STICKERS_LIBRARY_ROOT=<carpeta> cargo test --lib sweep_a_library_on_disk -- --ignored --nocapture`.
    #[test]
    #[ignore = "escribe en una biblioteca real; se lanza a mano"]
    fn sweep_a_library_on_disk() {
        let Ok(root) = std::env::var("STICKERS_LIBRARY_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let mut conn = Connection::open(root.join("library.db")).unwrap();
        db::init(&conn).unwrap();
        // The same daily copy the app makes before writing anything.
        let _ = db::backup(&root, &conn);
        let files = root.join("files");
        let thumbs = root.join("thumbs");
        // Chunks keep the database in step with the files, so stopping halfway
        // leaves the library consistent, and print the pace while it runs.
        let mut report = optimize::SweepReport::default();
        let rows = db::artwork_rows(&conn).unwrap();
        let total = rows.len();
        let mut rows = rows.into_iter();
        loop {
            let chunk: Vec<_> = rows.by_ref().take(25).collect();
            if chunk.is_empty() {
                break;
            }
            let made = optimize::sweep(&files, &thumbs, chunk);
            db::apply_artwork(&mut conn, &made.updates).unwrap();
            report.checked += made.report.checked;
            report.converted += made.report.converted;
            report.compressed += made.report.compressed;
            report.skipped += made.report.skipped;
            report.bytes_before += made.report.bytes_before;
            report.bytes_after += made.report.bytes_after;
            report.failures.extend(made.report.failures);
            println!(
                "{} de {} · comprimidos {} · {} → {} bytes",
                report.checked, total, report.compressed, report.bytes_before, report.bytes_after
            );
        }
        println!("{}", serde_json::to_string(&report).unwrap());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be the first plugin: a second launch focuses this window instead
        // of opening a rival process over the same SQLite file.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(
            tauri_plugin_log::Builder::new()
                .target(tauri_plugin_log::Target::new(
                    tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some("app".into()),
                    },
                ))
                .target(tauri_plugin_log::Target::new(
                    tauri_plugin_log::TargetKind::Stdout,
                ))
                .level(log::LevelFilter::Info)
                .max_file_size(2 * 1024 * 1024)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        // Opens the Cloudflare dashboard links in the system browser.
        .plugin(tauri_plugin_opener::init())
        // Checks GitHub for a newer release and installs it on request.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // Remembers the window's size and place between launches.
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(|app| {
            let root = app.path().app_data_dir()?;
            fs::create_dir_all(root.join("files"))?;
            fs::create_dir_all(root.join("thumbs"))?;
            let conn = Connection::open(root.join("library.db"))?;
            db::init(&conn)?;
            // A damaged file is reported now, in the log, instead of surfacing
            // later as an unreadable library.
            match db::check_integrity(&conn) {
                Ok(report) if report.trim() == "ok" => log::info!("base de datos íntegra"),
                Ok(report) => log::error!("integrity_check: {report}"),
                Err(message) => log::error!("no se pudo comprobar la base de datos: {message}"),
            }
            // One copy per day, before anything else writes to the library.
            match db::backup(&root, &conn) {
                Ok(Some(path)) => log::info!("copia de seguridad del día: {}", path.display()),
                Ok(None) => log::info!("la copia de seguridad de hoy ya existe"),
                Err(message) => log::warn!("no se pudo crear la copia de seguridad: {message}"),
            }
            app.manage(AppState {
                conn: Arc::new(Mutex::new(conn)),
                root,
                cancel_import: Arc::new(AtomicBool::new(false)),
                ai_cursor: Mutex::new(0),
                ai_cooldowns: Mutex::new(HashMap::new()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            import_paths,
            cancel_import,
            list_stickers,
            list_tags,
            list_series,
            list_tipos,
            set_sticker_classification,
            set_stickers_classification,
            merge_series,
            merge_tags,
            export_library,
            inspect_library_archive,
            import_library_archive,
            ai_status,
            ai_add_key,
            ai_update_key,
            ai_remove_key,
            ai_reorder_keys,
            ai_set_models,
            ai_describe,
            ai_classify,
            ai_normalize_tags,
            ai_series_suggestions,
            ai_test_key,
            update_sticker,
            set_sticker_tags,
            delete_stickers,
            library_info,
            recalc_dpi,
            optimize_library,
            sticker_contour,
            rectangular_stickers,
            reset_rectangular,
            nest_sheet,
            export_sheet_pdf,
            export_sheet_svg,
            check_sheet_artwork,
            save_artwork,
            save_sheet_project,
            open_sheet_project,
            list_saved_sheets,
            save_saved_sheet,
            open_saved_sheet,
            rename_saved_sheet,
            delete_saved_sheet,
            list_sheet_templates,
            save_sheet_template,
            open_sheet_template,
            delete_sheet_template,
            publish_status,
            publish_save,
            publish_open_cloudflare,
            publish_connect,
            publish_zones,
            publish_deploy,
            publish_preview,
            publish_domain,
            publish_domains,
            publish_domain_use,
            publish_domain_check,
            publish_order_link,
            reveal_library,
            reveal_artwork,
            copy_artwork
        ])
        .run(tauri::generate_context!())
        .expect("error al iniciar Sticker Nesting Studio");
}

