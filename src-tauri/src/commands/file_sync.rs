use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::panic::AssertUnwindSafe;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use md5::{Digest, Md5};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use walkdir::WalkDir;

use crate::panic_guard::run_guarded;

const SNAPSHOT_FILE: &str = ".llm-wiki/file-snapshot.json";
const QUEUE_FILE: &str = ".llm-wiki/file-change-queue.json";
const EVENT_QUEUE_UPDATED: &str = "file-sync://queue-updated";
const EVENT_CHANGED: &str = "file-sync://changed";
const MAX_HASH_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RETRY_COUNT: u32 = 3;
const APP_WRITE_IGNORE_MS: i64 = 4_000;
const QUEUE_EMIT_EVERY: usize = 25;
// Native watcher backends can lose events after overflow, sleep/wake, network
// share reconnects, or long Windows sessions without terminating the watcher.
// A low-frequency snapshot reconciliation makes the watcher self-healing on
// every supported platform while keeping steady-state filesystem load small.
const LINUX_WATCHER_RESCAN_INTERVAL_MS: i64 = 10_000;
const OTHER_WATCHER_RESCAN_INTERVAL_MS: i64 = 60_000;
const DEFAULT_SOURCE_WATCH_CONFIG_JSON: &str =
    include_str!("../../../src/lib/source-watch-defaults.json");

static QUEUE_LOCKS: OnceLock<Mutex<BTreeMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
static APP_WRITE_IGNORES: OnceLock<Mutex<BTreeMap<String, i64>>> = OnceLock::new();
static WATCHER_GENERATION: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_WRITE_GEN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct FileSyncState {
    inner: Mutex<FileSyncInner>,
}

#[derive(Default)]
struct FileSyncInner {
    watcher: Option<RecommendedWatcher>,
    project_id: Option<String>,
    project_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMeta {
    hash: Option<String>,
    size: u64,
    mtime_ms: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileSnapshot {
    version: u32,
    updated_at: i64,
    files: BTreeMap<String, FileMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FileChangeKind {
    Created,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FileChangeStatus {
    Pending,
    Processing,
    Done,
    Failed,
    Superseded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeTask {
    id: String,
    project_id: String,
    path: String,
    kind: FileChangeKind,
    status: FileChangeStatus,
    hash_before: Option<String>,
    hash_after: Option<String>,
    size: Option<u64>,
    mtime_ms: Option<i64>,
    created_at: i64,
    updated_at: i64,
    retry_count: u32,
    error: Option<String>,
    needs_rerun: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeQueue {
    version: u32,
    tasks: Vec<FileChangeTask>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeRescanResult {
    queue: FileChangeQueue,
    changed_tasks: Vec<FileChangeTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceWatchConfig {
    #[serde(default = "default_source_watch_enabled")]
    enabled: bool,
    #[serde(default = "default_source_watch_auto_ingest")]
    auto_ingest: bool,
    #[serde(default = "default_source_watch_include_extensions")]
    include_extensions: Vec<String>,
    #[serde(default = "default_source_watch_exclude_extensions")]
    exclude_extensions: Vec<String>,
    #[serde(default = "default_source_watch_exclude_dirs")]
    exclude_dirs: Vec<String>,
    #[serde(default = "default_source_watch_exclude_globs")]
    exclude_globs: Vec<String>,
    #[serde(default = "default_source_watch_max_file_size_mb")]
    max_file_size_mb: u64,
}

impl Default for SourceWatchConfig {
    fn default() -> Self {
        serde_json::from_str(DEFAULT_SOURCE_WATCH_CONFIG_JSON)
            .expect("source-watch-defaults.json must match SourceWatchConfig")
    }
}

fn default_source_watch_config() -> SourceWatchConfig {
    SourceWatchConfig::default()
}

fn default_source_watch_enabled() -> bool {
    default_source_watch_config().enabled
}

fn default_source_watch_auto_ingest() -> bool {
    default_source_watch_config().auto_ingest
}

fn default_source_watch_include_extensions() -> Vec<String> {
    default_source_watch_config().include_extensions
}

fn default_source_watch_exclude_extensions() -> Vec<String> {
    default_source_watch_config().exclude_extensions
}

fn default_source_watch_exclude_dirs() -> Vec<String> {
    default_source_watch_config().exclude_dirs
}

fn default_source_watch_exclude_globs() -> Vec<String> {
    default_source_watch_config().exclude_globs
}

fn default_source_watch_max_file_size_mb() -> u64 {
    default_source_watch_config().max_file_size_mb
}

fn normalize_source_watch_config(config: Option<SourceWatchConfig>) -> SourceWatchConfig {
    let mut config = config.unwrap_or_default();
    config.include_extensions = normalize_ext_list(config.include_extensions);
    config.exclude_extensions = normalize_ext_list(config.exclude_extensions);
    config.exclude_dirs = normalize_string_list(config.exclude_dirs);
    config.exclude_globs = normalize_string_list(config.exclude_globs);
    config.max_file_size_mb = config.max_file_size_mb.clamp(1, 4096);
    config
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileSyncPayload {
    project_id: String,
    tasks: Vec<FileChangeTask>,
}

#[tauri::command]
pub fn start_project_file_watcher(
    app: AppHandle,
    state: State<FileSyncState>,
    project_id: String,
    project_path: String,
    source_watch_config: Option<SourceWatchConfig>,
) -> Result<FileChangeRescanResult, String> {
    run_guarded("start_project_file_watcher", || {
        let root = PathBuf::from(project_path);
        let source_watch_config = normalize_source_watch_config(source_watch_config);
        let watcher_generation = WATCHER_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        ensure_sync_dir(&root)?;
        with_queue_lock(&root, || reset_processing_tasks(&root, &project_id))?;
        enqueue_startup_rescan_changes(&root, &project_id, &source_watch_config)?;
        let changed_tasks = process_queue(&app, &root, &project_id)?;

        let (tx, rx) = mpsc::sync_channel::<PathBuf>(8_192);
        let app_for_thread = app.clone();
        let root_for_thread = root.clone();
        let project_for_thread = project_id.clone();
        let config_for_thread = source_watch_config.clone();
        std::thread::spawn(move || {
            let mut pending = BTreeSet::<PathBuf>::new();
            let mut last_periodic_rescan = now_ms();
            loop {
                match rx.recv_timeout(Duration::from_millis(700)) {
                    Ok(path) => {
                        pending.insert(path);
                        while let Ok(path) = rx.try_recv() {
                            pending.insert(path);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if pending.is_empty() {
                            maybe_periodic_rescan(
                                &app_for_thread,
                                &root_for_thread,
                                &project_for_thread,
                                &config_for_thread,
                                watcher_generation,
                                &mut last_periodic_rescan,
                            );
                            continue;
                        }
                        let paths = pending.iter().cloned().collect::<Vec<_>>();
                        pending.clear();
                        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                            handle_changed_paths(
                                &app_for_thread,
                                &root_for_thread,
                                &project_for_thread,
                                &config_for_thread,
                                watcher_generation,
                                paths,
                            )
                        }));
                        match result {
                            Ok(Ok(())) => {}
                            Ok(Err(err)) => eprintln!("[file-sync] change handling failed: {err}"),
                            Err(_) => eprintln!("[file-sync] watcher worker recovered from panic"),
                        }
                        maybe_periodic_rescan(
                            &app_for_thread,
                            &root_for_thread,
                            &project_for_thread,
                            &config_for_thread,
                            watcher_generation,
                            &mut last_periodic_rescan,
                        );
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        let tx_for_watcher = tx.clone();
        let root_for_overflow = root.clone();
        let root_for_error = root.clone();
        let mut watcher = RecommendedWatcher::new(
            move |res: notify::Result<Event>| match res {
                Ok(event) => {
                    for path in event.paths {
                        if tx_for_watcher.try_send(path).is_err() {
                            let _ = tx_for_watcher.try_send(root_for_overflow.clone());
                            break;
                        }
                    }
                }
                Err(err) => {
                    eprintln!("[file-sync] watcher error; scheduling rescan: {err}");
                    let _ = tx_for_watcher.try_send(root_for_error.clone());
                }
            },
            Config::default(),
        )
        .map_err(|e| format!("Failed to create file watcher: {e}"))?;
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|e| format!("Failed to watch '{}': {e}", root.display()))?;
        for rel in ["raw/sources", "wiki"] {
            let path = root.join(rel);
            if path.exists() {
                if let Err(err) = watcher.watch(&path, RecursiveMode::Recursive) {
                    eprintln!(
                        "[file-sync] failed to add supplemental watch '{}': {err}",
                        path.display()
                    );
                }
            }
        }

        {
            let mut inner = state.inner.lock().map_err(|_| "file sync state poisoned")?;
            inner.watcher = Some(watcher);
            inner.project_id = Some(project_id.clone());
            inner.project_path = Some(root.clone());
        }

        let queue = with_queue_lock(&root, || read_queue(&root))?;
        emit_queue(&app, &project_id, &queue);
        Ok(FileChangeRescanResult {
            queue,
            changed_tasks,
        })
    })
}

#[tauri::command]
pub fn stop_project_file_watcher(state: State<FileSyncState>) -> Result<(), String> {
    run_guarded("stop_project_file_watcher", || {
        WATCHER_GENERATION.fetch_add(1, Ordering::SeqCst);
        let mut inner = state.inner.lock().map_err(|_| "file sync state poisoned")?;
        inner.watcher = None;
        inner.project_id = None;
        inner.project_path = None;
        Ok(())
    })
}

#[tauri::command]
pub fn rescan_project_files(
    app: AppHandle,
    project_id: String,
    project_path: String,
    source_watch_config: Option<SourceWatchConfig>,
    watch_roots_only: Option<bool>,
) -> Result<FileChangeRescanResult, String> {
    run_guarded("rescan_project_files", || {
        let root = PathBuf::from(project_path);
        let source_watch_config = normalize_source_watch_config(source_watch_config);
        ensure_sync_dir(&root)?;
        if watch_roots_only.unwrap_or(false) {
            enqueue_startup_rescan_changes(&root, &project_id, &source_watch_config)?;
        } else {
            enqueue_rescan_changes(&root, &project_id, &source_watch_config)?;
        }
        let changed_tasks = process_queue(&app, &root, &project_id)?;
        let queue = with_queue_lock(&root, || read_queue(&root))?;
        emit_queue(&app, &project_id, &queue);
        Ok(FileChangeRescanResult {
            queue,
            changed_tasks,
        })
    })
}

#[tauri::command]
pub fn invalidate_project_file_snapshot_paths(
    project_path: String,
    paths: Vec<String>,
) -> Result<(), String> {
    run_guarded("invalidate_project_file_snapshot_paths", || {
        let root = PathBuf::from(project_path);
        let rels = paths
            .iter()
            .map(|path| {
                normalize_rel_path(Path::new(path))
                    .ok_or_else(|| format!("invalid project-relative snapshot path: {path}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        with_queue_lock(&root, || {
            let mut snapshot = read_snapshot(&root)?;
            for rel in rels {
                snapshot.files.remove(&rel);
            }
            snapshot.updated_at = now_ms();
            write_snapshot(&root, &snapshot)
        })
    })
}

#[tauri::command]
pub fn get_file_change_queue(project_path: String) -> Result<FileChangeQueue, String> {
    run_guarded("get_file_change_queue", || {
        let root = PathBuf::from(project_path);
        with_queue_lock(&root, || read_queue(&root))
    })
}

#[tauri::command]
pub fn retry_file_change_task(
    app: AppHandle,
    project_id: String,
    project_path: String,
    task_id: String,
) -> Result<FileChangeQueue, String> {
    run_guarded("retry_file_change_task", || {
        let root = PathBuf::from(project_path);
        with_queue_lock(&root, || {
            let mut queue = read_queue(&root)?;
            let now = now_ms();
            for task in &mut queue.tasks {
                if task.id == task_id && task.project_id == project_id {
                    task.status = FileChangeStatus::Pending;
                    task.error = None;
                    task.retry_count = 0;
                    task.needs_rerun = false;
                    task.updated_at = now;
                }
            }
            write_queue(&root, &queue)
        })?;
        process_queue(&app, &root, &project_id)?;
        let queue = with_queue_lock(&root, || read_queue(&root))?;
        emit_queue(&app, &project_id, &queue);
        Ok(queue)
    })
}

#[tauri::command]
pub fn ignore_file_change_task(
    app: AppHandle,
    project_id: String,
    project_path: String,
    task_id: String,
) -> Result<FileChangeQueue, String> {
    run_guarded("ignore_file_change_task", || {
        let root = PathBuf::from(project_path);
        let queue = with_queue_lock(&root, || {
            let mut queue = read_queue(&root)?;
            queue
                .tasks
                .retain(|task| !(task.id == task_id && task.project_id == project_id));
            write_queue(&root, &queue)?;
            read_queue(&root)
        })?;
        emit_queue(&app, &project_id, &queue);
        Ok(queue)
    })
}

pub fn mark_app_write_path(path: &Path) {
    let key = path_key(path);
    let now = now_ms();
    let mut ignores = APP_WRITE_IGNORES
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ignores.retain(|_, expires_at| *expires_at > now);
    ignores.insert(key, now + APP_WRITE_IGNORE_MS);
}

fn handle_changed_paths(
    app: &AppHandle,
    root: &Path,
    project_id: &str,
    source_watch_config: &SourceWatchConfig,
    watcher_generation: u64,
    paths: Vec<PathBuf>,
) -> Result<(), String> {
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    let rules = SourceWatchRules::new(source_watch_config);
    let mut rels = BTreeSet::<String>::new();
    let mut app_written_rels = BTreeSet::<String>::new();
    let snapshot = with_queue_lock(root, || read_snapshot(root))?;
    for path in paths {
        if is_app_write_ignored(&path) {
            collect_known_paths(root, &path, &snapshot, &mut app_written_rels, &rules);
            continue;
        }
        if path.is_dir() {
            for entry in WalkDir::new(&path).into_iter().filter_map(Result::ok) {
                if entry.file_type().is_file() && !is_app_write_ignored(entry.path()) {
                    if let Some(rel) = relative_watch_path(
                        root,
                        entry.path(),
                        &rules,
                        entry.metadata().ok().map(|m| m.len()),
                    ) {
                        rels.insert(rel);
                    }
                }
            }
        } else if let Some(rel) = relative_watch_path(root, &path, &rules, None) {
            rels.insert(rel);
        } else if !path.exists() {
            collect_known_paths(root, &path, &snapshot, &mut rels, &rules);
        }
    }
    if !app_written_rels.is_empty() {
        sync_snapshot_paths(root, app_written_rels)?;
    }
    if rels.is_empty() {
        return Ok(());
    }
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    enqueue_paths(root, project_id, rels)?;
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    process_queue(app, root, project_id)?;
    let queue = with_queue_lock(root, || read_queue(root))?;
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    emit_queue(app, project_id, &queue);
    Ok(())
}

fn maybe_periodic_rescan(
    app: &AppHandle,
    root: &Path,
    project_id: &str,
    source_watch_config: &SourceWatchConfig,
    watcher_generation: u64,
    last_periodic_rescan: &mut i64,
) {
    let interval = if cfg!(target_os = "linux") {
        LINUX_WATCHER_RESCAN_INTERVAL_MS
    } else {
        OTHER_WATCHER_RESCAN_INTERVAL_MS
    };
    if now_ms() - *last_periodic_rescan < interval {
        return;
    }
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        rescan_watch_roots(
            app,
            root,
            project_id,
            source_watch_config,
            watcher_generation,
        )
    }));
    *last_periodic_rescan = now_ms();
    match result {
        Ok(Ok(())) => {}
        Ok(Err(err)) => eprintln!("[file-sync] periodic rescan failed: {err}"),
        Err(_) => eprintln!("[file-sync] periodic rescan recovered from panic"),
    }
}

fn rescan_watch_roots(
    app: &AppHandle,
    root: &Path,
    project_id: &str,
    source_watch_config: &SourceWatchConfig,
    watcher_generation: u64,
) -> Result<(), String> {
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    // Linux retains the broader reconciliation because recursive inotify
    // watches can miss subtree creation. Other platforms reconcile source
    // inputs only to avoid a recurring generated-wiki scan.
    let prefixes = if cfg!(target_os = "linux") {
        &["raw/sources", "wiki", "purpose.md", "schema.md"][..]
    } else {
        &["raw/sources"][..]
    };
    enqueue_rescan_changes_for_prefixes(root, project_id, prefixes, source_watch_config)?;
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    process_queue(app, root, project_id)?;
    let queue = with_queue_lock(root, || read_queue(root))?;
    if !is_active_watcher_generation(watcher_generation) {
        return Ok(());
    }
    emit_queue(app, project_id, &queue);
    Ok(())
}

fn is_active_watcher_generation(generation: u64) -> bool {
    WATCHER_GENERATION.load(Ordering::SeqCst) == generation
}

fn collect_known_paths(
    root: &Path,
    path: &Path,
    snapshot: &FileSnapshot,
    rels: &mut BTreeSet<String>,
    rules: &SourceWatchRules,
) {
    if path.is_dir() {
        for entry in WalkDir::new(path).into_iter().filter_map(Result::ok) {
            if entry.file_type().is_file() {
                if let Some(rel) = relative_watch_path(
                    root,
                    entry.path(),
                    rules,
                    entry.metadata().ok().map(|m| m.len()),
                ) {
                    rels.insert(rel);
                }
            }
        }
        return;
    }

    let Ok(rel_path) = path.strip_prefix(root) else {
        return;
    };
    let Some(rel) = normalize_rel_path(rel_path) else {
        return;
    };
    if !path.exists() {
        for known in snapshot.files.keys() {
            if known == &rel || known.starts_with(&format!("{rel}/")) {
                rels.insert(known.clone());
            }
        }
        return;
    }

    if should_watch_rel(&rel, rules) {
        rels.insert(rel);
    }
}

fn sync_snapshot_paths(root: &Path, rels: BTreeSet<String>) -> Result<(), String> {
    let metas = rels
        .into_iter()
        .map(|rel| read_meta(root, &rel).map(|meta| (rel, meta)))
        .collect::<Result<Vec<_>, _>>()?;

    with_queue_lock(root, || {
        let mut snapshot = read_snapshot(root)?;
        for (rel, meta) in metas {
            match meta {
                Some(meta) => {
                    snapshot.files.insert(rel, meta);
                }
                None => {
                    snapshot.files.remove(&rel);
                }
            }
        }
        snapshot.version = 1;
        snapshot.updated_at = now_ms();
        write_snapshot(root, &snapshot)
    })
}

fn enqueue_rescan_changes(
    root: &Path,
    project_id: &str,
    source_watch_config: &SourceWatchConfig,
) -> Result<(), String> {
    let rules = SourceWatchRules::new(source_watch_config);
    let mut rels = BTreeSet::<String>::new();
    for entry in WalkDir::new(root).into_iter().filter_map(Result::ok) {
        if entry.file_type().is_file() {
            if let Some(rel) = relative_watch_path(
                root,
                entry.path(),
                &rules,
                entry.metadata().ok().map(|m| m.len()),
            ) {
                rels.insert(rel);
            }
        }
    }

    let snapshot = with_queue_lock(root, || read_snapshot(root))?;
    for rel in snapshot.files.keys() {
        if !root.join(rel).exists() {
            rels.insert(rel.clone());
        }
    }
    enqueue_paths(root, project_id, rels)
}

fn enqueue_startup_rescan_changes(
    root: &Path,
    project_id: &str,
    source_watch_config: &SourceWatchConfig,
) -> Result<(), String> {
    enqueue_rescan_changes_for_prefixes(
        root,
        project_id,
        &["raw/sources", "wiki", "purpose.md", "schema.md"],
        source_watch_config,
    )
}

fn enqueue_rescan_changes_for_prefixes(
    root: &Path,
    project_id: &str,
    prefixes: &[&str],
    source_watch_config: &SourceWatchConfig,
) -> Result<(), String> {
    let rules = SourceWatchRules::new(source_watch_config);
    let mut rels = BTreeSet::<String>::new();
    let mut app_written_rels = BTreeSet::<String>::new();
    let snapshot = with_queue_lock(root, || read_snapshot(root))?;
    for prefix in prefixes {
        let path = root.join(prefix);
        if path.is_file() {
            if let Some(rel) = relative_watch_path(
                root,
                &path,
                &rules,
                fs::metadata(&path).ok().map(|m| m.len()),
            ) {
                if is_app_write_ignored(&path) {
                    app_written_rels.insert(rel);
                    continue;
                }
                let old = snapshot.files.get(&rel);
                let fast = read_meta_fast(root, &rel)?;
                if old.map(|m| (m.size, m.mtime_ms)) != fast.as_ref().map(|m| (m.size, m.mtime_ms))
                {
                    rels.insert(rel);
                }
            }
        } else if path.exists() {
            for entry in WalkDir::new(&path).into_iter().filter_map(Result::ok) {
                if entry.file_type().is_file() {
                    if let Some(rel) = relative_watch_path(
                        root,
                        entry.path(),
                        &rules,
                        entry.metadata().ok().map(|m| m.len()),
                    ) {
                        if is_app_write_ignored(entry.path()) {
                            app_written_rels.insert(rel);
                            continue;
                        }
                        let old = snapshot.files.get(&rel);
                        let fast = read_meta_fast(root, &rel)?;
                        if old.map(|m| (m.size, m.mtime_ms))
                            != fast.as_ref().map(|m| (m.size, m.mtime_ms))
                        {
                            rels.insert(rel);
                        }
                    }
                }
            }
        }
    }

    for rel in snapshot.files.keys() {
        if prefixes
            .iter()
            .any(|prefix| rel == *prefix || rel.starts_with(&format!("{prefix}/")))
            && !root.join(rel).exists()
        {
            rels.insert(rel.clone());
        }
    }

    if !app_written_rels.is_empty() {
        sync_snapshot_paths(root, app_written_rels)?;
    }
    enqueue_paths(root, project_id, rels)
}

type PathChange = (String, FileChangeKind, Option<FileMeta>, Option<FileMeta>);

fn enqueue_paths(root: &Path, project_id: &str, rels: BTreeSet<String>) -> Result<(), String> {
    let (snapshot, snapshot_gen) = with_queue_lock(root, || {
        Ok((
            read_snapshot(root)?,
            SNAPSHOT_WRITE_GEN.load(Ordering::SeqCst),
        ))
    })?;
    let (changes, unchanged) = collect_path_changes(root, &snapshot, rels)?;
    commit_enqueued_paths(root, project_id, snapshot_gen, changes, unchanged)
}

fn collect_path_changes(
    root: &Path,
    snapshot: &FileSnapshot,
    rels: BTreeSet<String>,
) -> Result<(Vec<PathChange>, Vec<(String, Option<FileMeta>)>), String> {
    let mut changes = Vec::new();
    let mut unchanged = Vec::new();

    for rel in rels {
        let old = snapshot.files.get(&rel).cloned();
        // Intentional TOCTOU trade-off: `read_meta` can be expensive
        // because it may hash file contents, so it runs outside the queue
        // lock. If another worker updates the snapshot before this task is
        // enqueued, the task may be redundant; processing it is harmless and
        // self-corrects by writing the current on-disk meta back to snapshot.
        let new = read_meta(root, &rel)?;
        if old.as_ref().map(|m| (&m.hash, m.size)) == new.as_ref().map(|m| (&m.hash, m.size)) {
            unchanged.push((rel, new));
            continue;
        }

        let kind = match (&old, &new) {
            (None, Some(_)) => FileChangeKind::Created,
            (Some(_), None) => FileChangeKind::Deleted,
            (Some(_), Some(_)) => FileChangeKind::Modified,
            (None, None) => continue,
        };
        changes.push((rel, kind, old, new));
    }

    Ok((changes, unchanged))
}

fn commit_enqueued_paths(
    root: &Path,
    project_id: &str,
    snapshot_gen: u64,
    mut changes: Vec<PathChange>,
    unchanged: Vec<(String, Option<FileMeta>)>,
) -> Result<(), String> {
    if changes.is_empty() && unchanged.is_empty() {
        return Ok(());
    }

    with_queue_lock(root, || {
        let mut queue = read_queue(root)?;
        let now = now_ms();
        let mut unchanged_keys = BTreeSet::new();
        if !unchanged.is_empty() {
            if SNAPSHOT_WRITE_GEN.load(Ordering::SeqCst) != snapshot_gen {
                // A concurrent snapshot write may have stored an interim hash
                // after the initial snapshot read; re-check unchanged paths
                // against the current snapshot so a put-back file is not dropped.
                let current_snapshot = read_snapshot(root)?;
                for (rel, new) in unchanged {
                    let current_old = current_snapshot.files.get(&rel).cloned();
                    if current_old.as_ref().map(|m| (&m.hash, m.size))
                        == new.as_ref().map(|m| (&m.hash, m.size))
                    {
                        unchanged_keys.insert(normalize_key(&rel));
                        continue;
                    }
                    let kind = match (&current_old, &new) {
                        (None, Some(_)) => FileChangeKind::Created,
                        (Some(_), None) => FileChangeKind::Deleted,
                        (Some(_), Some(_)) => FileChangeKind::Modified,
                        (None, None) => continue,
                    };
                    changes.push((rel, kind, current_old, new));
                }
            } else {
                for (rel, _) in unchanged {
                    unchanged_keys.insert(normalize_key(&rel));
                }
            }
        }

        let mut dirty = !changes.is_empty();
        // A file put back to its snapshot state while its task is Processing may
        // already have been hashed in between, so that hash must not be kept.
        for task in &mut queue.tasks {
            if task.project_id == project_id
                && task.status == FileChangeStatus::Processing
                && unchanged_keys.contains(&normalize_key(&task.path))
            {
                task.needs_rerun = true;
                task.updated_at = now;
                dirty = true;
            }
        }
        for (rel, kind, old, new) in changes {
            upsert_task(&mut queue, project_id, &rel, kind, old, new, now);
        }
        if dirty {
            write_queue(root, &queue)?;
        }
        Ok(())
    })
}

fn upsert_task(
    queue: &mut FileChangeQueue,
    project_id: &str,
    rel: &str,
    kind: FileChangeKind,
    old: Option<FileMeta>,
    new: Option<FileMeta>,
    now: i64,
) {
    if let Some(task) = queue.tasks.iter_mut().find(|t| {
        t.project_id == project_id
            && normalize_key(&t.path) == normalize_key(rel)
            && matches!(
                t.status,
                FileChangeStatus::Pending | FileChangeStatus::Processing | FileChangeStatus::Failed
            )
    }) {
        task.kind = merge_kind(&task.kind, &kind);
        task.hash_after = new.as_ref().and_then(|m| m.hash.clone());
        task.size = new.as_ref().or(old.as_ref()).map(|m| m.size);
        task.mtime_ms = new.as_ref().map(|m| m.mtime_ms);
        task.updated_at = now;
        if task.status == FileChangeStatus::Failed {
            if task.retry_count < MAX_RETRY_COUNT {
                task.status = FileChangeStatus::Pending;
                task.error = None;
            } else {
                task.error = Some(format!("Retry limit reached ({MAX_RETRY_COUNT})"));
            }
        } else if task.status == FileChangeStatus::Processing {
            task.needs_rerun = true;
            task.error = None;
        } else {
            task.error = None;
        }
        return;
    }

    queue.tasks.push(FileChangeTask {
        id: format!("change_{}_{}", now, stable_path_hash(rel)),
        project_id: project_id.to_string(),
        path: rel.to_string(),
        kind,
        status: FileChangeStatus::Pending,
        hash_before: old.as_ref().and_then(|m| m.hash.clone()),
        hash_after: new.as_ref().and_then(|m| m.hash.clone()),
        // Deleted tasks need the previous size so frontend rename detection
        // can reject empty/tiny hash matches without disabling all moves.
        size: new.as_ref().or(old.as_ref()).map(|m| m.size),
        mtime_ms: new.as_ref().map(|m| m.mtime_ms),
        created_at: now,
        updated_at: now,
        retry_count: 0,
        error: None,
        needs_rerun: false,
    });
}

fn process_queue(
    app: &AppHandle,
    root: &Path,
    project_id: &str,
) -> Result<Vec<FileChangeTask>, String> {
    process_queue_inner(
        root,
        project_id,
        |queue| emit_queue(app, project_id, queue),
        |tasks| emit_changed_batch(app, project_id, tasks),
    )
}

fn pick_chunk(root: &Path, project_id: &str) -> Result<(Vec<FileChangeTask>, FileChangeQueue), String> {
    // One chunk per pass: the queue and the snapshot are whole-file JSON,
    // so touching them once per task is quadratic for large batches.
    with_queue_lock(root, || {
        let mut queue = read_queue(root)?;
        let now = now_ms();
        // Updates match by (project_id, id), so a duplicate id waits for a
        // later pass instead of colliding with an active Processing task.
        let mut active_ids = queue
            .tasks
            .iter()
            .filter(|task| {
                task.project_id == project_id && task.status == FileChangeStatus::Processing
            })
            .map(|task| task.id.clone())
            .collect::<BTreeSet<_>>();
        let mut picked = Vec::<FileChangeTask>::new();
        for task in &mut queue.tasks {
            if picked.len() == QUEUE_EMIT_EVERY {
                break;
            }
            if task.project_id == project_id
                && task.status == FileChangeStatus::Pending
                && active_ids.insert(task.id.clone())
            {
                task.status = FileChangeStatus::Processing;
                task.needs_rerun = false;
                task.updated_at = now;
                picked.push(task.clone());
            }
        }
        if !picked.is_empty() {
            write_queue(root, &queue)?;
        }
        Ok((picked, queue))
    })
}

fn commit_chunk(
    root: &Path,
    project_id: &str,
    picked: &[FileChangeTask],
    results: Vec<Result<Option<FileMeta>, String>>,
) -> Result<(Vec<FileChangeTask>, FileChangeQueue), String> {
    with_queue_lock(root, || {
        let outcome = (|| {
            let mut queue = read_queue(root)?;
            let mut finished = Vec::<FileChangeTask>::new();
            let mut metas = Vec::<(String, Option<FileMeta>)>::new();
            for (task, meta_result) in picked.iter().zip(results) {
                let Some(current) = queue.tasks.iter_mut().find(|t| {
                    t.project_id == project_id
                        && t.id == task.id
                        && t.status == FileChangeStatus::Processing
                        && (t.updated_at == task.updated_at || t.needs_rerun)
                }) else {
                    continue;
                };
                // Check needs_rerun even when updated_at matches: enqueue_paths
                // can run in the same millisecond as pick_chunk.
                if current.needs_rerun {
                    current.status = FileChangeStatus::Pending;
                    current.needs_rerun = false;
                    current.updated_at = now_ms();
                    continue;
                }
                match meta_result {
                    Ok(meta) => {
                        metas.push((task.path.clone(), meta));
                        current.status = FileChangeStatus::Done;
                        current.error = None;
                    }
                    Err(err) => {
                        current.status = FileChangeStatus::Failed;
                        current.error = Some(err);
                        current.retry_count += 1;
                    }
                }
                current.updated_at = now_ms();
                finished.push(task.clone());
            }
            // Snapshot before queue: after a crash between the two, the tasks
            // are still Processing on disk and reset_processing_tasks redoes them.
            if !metas.is_empty() {
                write_metas_to_snapshot(root, metas)?;
            }
            queue
                .tasks
                .retain(|task| task.status != FileChangeStatus::Done);
            write_queue(root, &queue)?;
            Ok((finished, queue))
        })();
        if outcome.is_err() {
            // Nothing picks up Processing tasks before the next project
            // open, so do not strand the whole chunk there.
            let _ = release_tasks(root, picked);
        }
        outcome
    })
}

fn process_queue_inner(
    root: &Path,
    project_id: &str,
    mut on_queue: impl FnMut(&FileChangeQueue),
    mut on_changed: impl FnMut(Vec<FileChangeTask>),
) -> Result<Vec<FileChangeTask>, String> {
    let mut changed_tasks = Vec::<FileChangeTask>::new();
    let mut all_changed_tasks = Vec::<FileChangeTask>::new();
    let mut processed_since_emit = 0_usize;
    let mut emitted_processing = false;
    loop {
        let (picked, queue) = match pick_chunk(root, project_id) {
            Ok(result) => result,
            Err(err) => {
                on_changed(changed_tasks);
                return Err(err);
            }
        };
        if picked.is_empty() {
            on_changed(changed_tasks);
            on_queue(&queue);
            return Ok(all_changed_tasks);
        }
        if !emitted_processing {
            emitted_processing = true;
            on_queue(&queue);
        }

        let results = picked
            .iter()
            .map(|task| read_meta(root, &task.path))
            .collect::<Vec<_>>();
        let (finished, queue) = match commit_chunk(root, project_id, &picked, results) {
            Ok(result) => result,
            Err(err) => {
                on_changed(changed_tasks);
                return Err(err);
            }
        };
        processed_since_emit += finished.len();
        all_changed_tasks.extend(finished.iter().cloned());
        changed_tasks.extend(finished);
        if processed_since_emit >= QUEUE_EMIT_EVERY {
            processed_since_emit = 0;
            on_queue(&queue);
        }
    }
}

fn release_tasks(root: &Path, picked: &[FileChangeTask]) -> Result<(), String> {
    let mut queue = read_queue(root)?;
    let mut changed = false;
    for task in &mut queue.tasks {
        if task.status == FileChangeStatus::Processing
            && picked.iter().any(|other| {
                other.project_id == task.project_id
                    && other.id == task.id
                    && (other.updated_at == task.updated_at || task.needs_rerun)
            })
        {
            task.status = FileChangeStatus::Pending;
            task.needs_rerun = false;
            task.updated_at = now_ms();
            changed = true;
        }
    }
    if changed {
        write_queue(root, &queue)?;
    }
    Ok(())
}

#[cfg(test)]
fn apply_task_to_snapshot(root: &Path, task: &FileChangeTask) -> Result<(), String> {
    let meta = read_meta(root, &task.path)?;
    with_queue_lock(root, || {
        write_metas_to_snapshot(root, vec![(task.path.clone(), meta)])
    })
}

fn write_metas_to_snapshot(
    root: &Path,
    metas: Vec<(String, Option<FileMeta>)>,
) -> Result<(), String> {
    let mut snapshot = read_snapshot(root)?;
    for (path, meta) in metas {
        match meta {
            Some(meta) => {
                snapshot.files.insert(path, meta);
            }
            None => {
                snapshot.files.remove(&path);
            }
        }
    }
    snapshot.version = 1;
    snapshot.updated_at = now_ms();
    write_snapshot(root, &snapshot)
}

fn reset_processing_tasks(root: &Path, project_id: &str) -> Result<(), String> {
    let mut queue = read_queue(root)?;
    let mut changed = false;
    queue.tasks.retain(|task| task.project_id == project_id);
    for task in &mut queue.tasks {
        if task.status == FileChangeStatus::Processing {
            task.status = FileChangeStatus::Pending;
            task.needs_rerun = false;
            task.error = None;
            task.updated_at = now_ms();
            changed = true;
        }
    }
    if changed {
        write_queue(root, &queue)?;
    }
    Ok(())
}

fn read_meta(root: &Path, rel: &str) -> Result<Option<FileMeta>, String> {
    let path = root.join(rel);
    if !path.exists() {
        return Ok(None);
    }
    let meta = fs::metadata(&path).map_err(|e| format!("metadata failed for {rel}: {e}"))?;
    if !meta.is_file() {
        return Ok(None);
    }
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let hash = if size <= MAX_HASH_BYTES {
        Some(md5_file(&path)?)
    } else {
        None
    };
    Ok(Some(FileMeta {
        hash,
        size,
        mtime_ms,
    }))
}

fn read_meta_fast(root: &Path, rel: &str) -> Result<Option<FileMeta>, String> {
    let path = root.join(rel);
    if !path.exists() {
        return Ok(None);
    }
    let meta = fs::metadata(&path).map_err(|e| format!("metadata failed for {rel}: {e}"))?;
    if !meta.is_file() {
        return Ok(None);
    }
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    Ok(Some(FileMeta {
        hash: None,
        size,
        mtime_ms,
    }))
}

fn md5_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("open failed for '{}': {e}", path.display()))?;
    let mut hasher = Md5::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("read failed for '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn relative_watch_path(
    root: &Path,
    path: &Path,
    rules: &SourceWatchRules,
    size: Option<u64>,
) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let rel = normalize_rel_path(rel)?;
    if !should_watch_rel(&rel, rules) {
        return None;
    }
    if rel.starts_with("raw/sources/") && path.exists() {
        let max_bytes = rules.config.max_file_size_mb.saturating_mul(1024 * 1024);
        let size = size.or_else(|| fs::metadata(path).ok().map(|m| m.len()))?;
        if size > max_bytes {
            return None;
        }
    }
    Some(rel)
}

fn normalize_rel_path(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(s) => parts.push(s.to_string_lossy().to_string()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

fn should_watch_rel(rel: &str, rules: &SourceWatchRules) -> bool {
    if rel.is_empty() {
        return false;
    }
    let lower = rel.to_lowercase();
    if lower.contains("/.llm-wiki/")
        || lower.starts_with(".llm-wiki/")
        // App-managed generated media is intentionally ignored here. The
        // source markdown references drive graph/index refresh; media bytes
        // themselves are not analyzed by the wiki pipeline.
        || lower.starts_with("wiki/media/")
        || lower.ends_with(".ds_store")
    {
        return false;
    }
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    if name == "thumbs.db" || name == "desktop.ini" {
        return false;
    }
    if rules.matches_excluded_dir(&lower) {
        return false;
    }
    if rules
        .exclude_globs
        .iter()
        .any(|pattern| wildcard_match(pattern, rel) || wildcard_match(pattern, name))
    {
        return false;
    }
    if rel.starts_with("raw/sources/") {
        let ext = extension_of(name);
        if !ext.is_empty() && rules.exclude_extensions.contains(ext) {
            return false;
        }
        if !rules.include_extensions.is_empty()
            && (ext.is_empty() || !rules.include_extensions.contains(ext))
        {
            return false;
        }
        return true;
    }
    rel == "purpose.md" || rel == "schema.md" || (rel.starts_with("wiki/") && rel.ends_with(".md"))
}

struct SourceWatchRules<'a> {
    config: &'a SourceWatchConfig,
    include_extensions: BTreeSet<String>,
    exclude_extensions: BTreeSet<String>,
    exclude_dirs: BTreeSet<String>,
    exclude_globs: Vec<String>,
}

impl<'a> SourceWatchRules<'a> {
    fn new(config: &'a SourceWatchConfig) -> Self {
        Self {
            config,
            include_extensions: config.include_extensions.iter().cloned().collect(),
            exclude_extensions: config.exclude_extensions.iter().cloned().collect(),
            exclude_dirs: config
                .exclude_dirs
                .iter()
                .map(|dir| normalize_rel_string(dir).to_lowercase())
                .filter(|dir| !dir.is_empty())
                .collect(),
            exclude_globs: config.exclude_globs.iter().cloned().collect(),
        }
    }

    fn matches_excluded_dir(&self, rel_lower: &str) -> bool {
        self.exclude_dirs.iter().any(|dir| {
            if dir.contains('/') {
                rel_lower == dir
                    || rel_lower.starts_with(&format!("{dir}/"))
                    || rel_lower.contains(&format!("/{dir}/"))
            } else {
                rel_lower.split('/').any(|part| part == dir)
            }
        })
    }
}

fn normalize_rel_string(value: &str) -> String {
    value.replace('\\', "/").trim_matches('/').to_string()
}

fn extension_of(name: &str) -> &str {
    name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("")
}

fn normalize_ext_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|value| value.trim().trim_start_matches('.').to_lowercase())
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn normalize_string_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.to_lowercase().chars().collect::<Vec<_>>();
    let value = value.to_lowercase().chars().collect::<Vec<_>>();
    wildcard_match_inner(&pattern, &value)
}

fn wildcard_match_inner(pattern: &[char], value: &[char]) -> bool {
    let (mut p, mut v) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut match_after_star = 0usize;
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == value[v]) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            match_after_star = v;
            p += 1;
        } else if let Some(star_pos) = star {
            p = star_pos + 1;
            match_after_star += 1;
            v = match_after_star;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

fn merge_kind(existing: &FileChangeKind, incoming: &FileChangeKind) -> FileChangeKind {
    match (existing, incoming) {
        (FileChangeKind::Deleted, FileChangeKind::Created)
        | (FileChangeKind::Created, FileChangeKind::Deleted)
        | (_, FileChangeKind::Modified) => FileChangeKind::Modified,
        (_, kind) => kind.clone(),
    }
}

fn emit_queue(app: &AppHandle, project_id: &str, queue: &FileChangeQueue) {
    let payload = FileSyncPayload {
        project_id: project_id.to_string(),
        tasks: queue.tasks.clone(),
    };
    let _ = app.emit(EVENT_QUEUE_UPDATED, payload);
}

fn emit_changed_batch(app: &AppHandle, project_id: &str, tasks: Vec<FileChangeTask>) {
    if tasks.is_empty() {
        return;
    }
    let payload = FileSyncPayload {
        project_id: project_id.to_string(),
        tasks,
    };
    let _ = app.emit(EVENT_CHANGED, payload);
}

fn ensure_sync_dir(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root.join(".llm-wiki"))
        .map_err(|e| format!("Failed to create .llm-wiki: {e}"))
}

fn read_snapshot(root: &Path) -> Result<FileSnapshot, String> {
    read_json(root.join(SNAPSHOT_FILE)).map(|mut s: FileSnapshot| {
        if s.version == 0 {
            s.version = 1;
        }
        s
    })
}

fn write_snapshot(root: &Path, snapshot: &FileSnapshot) -> Result<(), String> {
    write_json(root.join(SNAPSHOT_FILE), snapshot)?;
    SNAPSHOT_WRITE_GEN.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

fn read_queue(root: &Path) -> Result<FileChangeQueue, String> {
    read_json(root.join(QUEUE_FILE)).map(|mut q: FileChangeQueue| {
        if q.version == 0 {
            q.version = 1;
        }
        q
    })
}

fn write_queue(root: &Path, queue: &FileChangeQueue) -> Result<(), String> {
    write_json(root.join(QUEUE_FILE), queue)
}

fn read_json<T>(path: PathBuf) -> Result<T, String>
where
    T: Default + for<'de> Deserialize<'de>,
{
    if !path.exists() {
        return Ok(T::default());
    }
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("Failed to parse '{}': {e}", path.display()))
}

fn write_json<T: Serialize>(path: PathBuf, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create '{}': {e}", parent.display()))?;
    }
    let text =
        serde_json::to_string_pretty(value).map_err(|e| format!("JSON encode failed: {e}"))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "file-sync.json".to_string());
    let tmp_path = path.with_file_name(format!(
        ".{file_name}.{}.tmp",
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(now_ms)
    ));
    fs::write(&tmp_path, text)
        .map_err(|e| format!("Failed to write '{}': {e}", tmp_path.display()))?;
    #[cfg(windows)]
    {
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| format!("Failed to replace '{}': {e}", path.display()))?;
        }
    }
    fs::rename(&tmp_path, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "Failed to move '{}' to '{}': {e}",
            tmp_path.display(),
            path.display()
        )
    })
}

fn stable_path_hash(path: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(path.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    digest[..12].to_string()
}

fn normalize_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn queue_lock_for(root: &Path) -> Arc<Mutex<()>> {
    let key = path_key(root);
    let mut locks = QUEUE_LOCKS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    locks
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn with_queue_lock<T>(root: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let lock = queue_lock_for(root);
    let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f()
}

fn path_key(path: &Path) -> String {
    if let Ok(canonical) = path.canonicalize() {
        return normalize_path_key(&canonical);
    }

    let mut existing = path.to_path_buf();
    let mut suffix = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|name| name.to_os_string()) else {
            return normalize_path_key(path);
        };
        suffix.push(name);
        if !existing.pop() {
            return normalize_path_key(path);
        }
    }

    let Ok(mut canonical) = existing.canonicalize() else {
        return normalize_path_key(path);
    };
    for part in suffix.iter().rev() {
        canonical.push(part);
    }
    normalize_path_key(&canonical)
}

fn normalize_path_key(path: &Path) -> String {
    normalize_key(&path.to_string_lossy().replace('\\', "/"))
}

fn is_app_write_ignored(path: &Path) -> bool {
    let key = path_key(path);
    let now = now_ms();
    let mut ignores = APP_WRITE_IGNORES
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ignores.retain(|_, expires_at| *expires_at > now);
    ignores
        .keys()
        .any(|ignored| key == *ignored || key.starts_with(&format!("{ignored}/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("llm-wiki-file-sync-{name}-{stamp}"));
        fs::create_dir_all(root.join("raw/sources")).unwrap();
        root
    }

    fn default_watch_config() -> SourceWatchConfig {
        SourceWatchConfig::default()
    }

    #[test]
    fn md5_detects_same_size_content_changes() {
        let root = temp_root("same-size");
        let rel = "raw/sources/a.md";
        fs::write(root.join(rel), "aaaa").unwrap();

        ensure_sync_dir(&root).unwrap();
        enqueue_rescan_changes(&root, "p1", &default_watch_config()).unwrap();
        let first = read_queue(&root).unwrap().tasks[0].clone();
        apply_task_to_snapshot(&root, &first).unwrap();
        write_queue(
            &root,
            &FileChangeQueue {
                version: 1,
                tasks: vec![],
            },
        )
        .unwrap();

        fs::write(root.join(rel), "bbbb").unwrap();
        enqueue_paths(&root, "p1", BTreeSet::from([rel.to_string()])).unwrap();
        let queue = read_queue(&root).unwrap();

        assert_eq!(queue.tasks.len(), 1);
        assert_eq!(queue.tasks[0].kind, FileChangeKind::Modified);
        assert_ne!(queue.tasks[0].hash_before, queue.tasks[0].hash_after);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn repeated_changes_upsert_one_pending_task() {
        let root = temp_root("dedupe");
        let rel = "raw/sources/a.md";
        fs::write(root.join(rel), "one").unwrap();

        ensure_sync_dir(&root).unwrap();
        enqueue_paths(&root, "p1", BTreeSet::from([rel.to_string()])).unwrap();
        fs::write(root.join(rel), "two").unwrap();
        enqueue_paths(&root, "p1", BTreeSet::from([rel.to_string()])).unwrap();

        let queue = read_queue(&root).unwrap();
        assert_eq!(queue.tasks.len(), 1);
        assert_eq!(queue.tasks[0].status, FileChangeStatus::Pending);
        assert_eq!(queue.tasks[0].path, rel);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn directory_delete_expands_snapshot_children() {
        let root = temp_root("dir-delete");
        let a = "raw/sources/folder/a.md";
        let b = "raw/sources/folder/b.md";
        fs::create_dir_all(root.join("raw/sources/folder")).unwrap();
        fs::write(root.join(a), "a").unwrap();
        fs::write(root.join(b), "b").unwrap();

        ensure_sync_dir(&root).unwrap();
        sync_snapshot_paths(&root, BTreeSet::from([a.to_string(), b.to_string()])).unwrap();
        fs::remove_dir_all(root.join("raw/sources/folder")).unwrap();

        let mut rels = BTreeSet::new();
        let snapshot = read_snapshot(&root).unwrap();
        let config = default_watch_config();
        let rules = SourceWatchRules::new(&config);
        collect_known_paths(
            &root,
            &root.join("raw/sources/folder"),
            &snapshot,
            &mut rels,
            &rules,
        );

        assert_eq!(rels, BTreeSet::from([a.to_string(), b.to_string()]));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn prefix_rescan_detects_raw_source_mount_style_changes() {
        let root = temp_root("prefix-rescan");
        let old = "raw/sources/old.md";
        let new = "raw/sources/new.md";
        fs::write(root.join(old), "old").unwrap();

        ensure_sync_dir(&root).unwrap();
        sync_snapshot_paths(&root, BTreeSet::from([old.to_string()])).unwrap();
        fs::remove_file(root.join(old)).unwrap();
        fs::write(root.join(new), "new").unwrap();

        enqueue_rescan_changes_for_prefixes(&root, "p1", &["raw/sources"], &default_watch_config())
            .unwrap();
        let queue = read_queue(&root).unwrap();
        let by_path = queue
            .tasks
            .iter()
            .map(|task| (task.path.as_str(), task.kind.clone()))
            .collect::<BTreeMap<_, _>>();

        assert_eq!(by_path.get(old), Some(&FileChangeKind::Deleted));
        assert_eq!(by_path.get(new), Some(&FileChangeKind::Created));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalidating_snapshot_paths_makes_existing_files_detectable_again() {
        let root = temp_root("invalidate-snapshot");
        let rel = "raw/sources/retry.md";
        fs::write(root.join(rel), "retry me").unwrap();
        ensure_sync_dir(&root).unwrap();
        sync_snapshot_paths(&root, BTreeSet::from([rel.to_string()])).unwrap();

        invalidate_project_file_snapshot_paths(
            root.to_string_lossy().to_string(),
            vec![rel.to_string()],
        )
        .unwrap();
        enqueue_rescan_changes_for_prefixes(&root, "p1", &["raw/sources"], &default_watch_config())
            .unwrap();

        let queue = read_queue(&root).unwrap();
        assert!(queue
            .tasks
            .iter()
            .any(|task| { task.path == rel && task.kind == FileChangeKind::Created }));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn startup_rescan_scans_watch_roots_without_full_project_walk() {
        let root = temp_root("startup-prefixes");
        fs::create_dir_all(root.join("wiki/entities")).unwrap();
        fs::create_dir_all(root.join("unwatched/deep")).unwrap();
        fs::write(root.join("raw/sources/source.md"), "source").unwrap();
        fs::write(
            root.join("wiki/entities/topic.md"),
            "---\ntitle: Topic\n---\n",
        )
        .unwrap();
        fs::write(root.join("purpose.md"), "purpose").unwrap();
        fs::write(root.join("schema.md"), "schema").unwrap();
        fs::write(root.join("unwatched/deep/note.md"), "ignore").unwrap();

        ensure_sync_dir(&root).unwrap();
        enqueue_startup_rescan_changes(&root, "p1", &default_watch_config()).unwrap();
        let queue = read_queue(&root).unwrap();
        let paths = queue
            .tasks
            .iter()
            .map(|task| task.path.as_str())
            .collect::<BTreeSet<_>>();

        assert!(paths.contains("raw/sources/source.md"));
        assert!(paths.contains("wiki/entities/topic.md"));
        assert!(paths.contains("purpose.md"));
        assert!(paths.contains("schema.md"));
        assert!(!paths.contains("unwatched/deep/note.md"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn app_written_paths_update_snapshot_without_queueing() {
        let root = temp_root("app-write");
        let rel = "raw/sources/a.md";
        let path = root.join(rel);
        fs::write(&path, "old").unwrap();

        ensure_sync_dir(&root).unwrap();
        sync_snapshot_paths(&root, BTreeSet::from([rel.to_string()])).unwrap();
        fs::write(&path, "new").unwrap();
        mark_app_write_path(&path);

        let mut app_written_rels = BTreeSet::new();
        let snapshot = read_snapshot(&root).unwrap();
        if is_app_write_ignored(&path) {
            let config = default_watch_config();
            let rules = SourceWatchRules::new(&config);
            collect_known_paths(&root, &path, &snapshot, &mut app_written_rels, &rules);
        }
        sync_snapshot_paths(&root, app_written_rels).unwrap();

        let queue = read_queue(&root).unwrap();
        let snapshot = read_snapshot(&root).unwrap();
        assert!(queue.tasks.is_empty());
        assert_eq!(
            snapshot.files.get(rel).and_then(|m| m.hash.clone()),
            read_meta(&root, rel).unwrap().and_then(|m| m.hash)
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn retry_limit_keeps_failed_task_failed_on_new_changes() {
        let root = temp_root("retry-limit");
        let rel = "raw/sources/a.md";
        fs::write(root.join(rel), "one").unwrap();

        ensure_sync_dir(&root).unwrap();
        let mut queue = FileChangeQueue {
            version: 1,
            tasks: vec![FileChangeTask {
                id: "t1".into(),
                project_id: "p1".into(),
                path: rel.into(),
                kind: FileChangeKind::Modified,
                status: FileChangeStatus::Failed,
                hash_before: None,
                hash_after: None,
                size: None,
                mtime_ms: None,
                created_at: 1,
                updated_at: 1,
                retry_count: MAX_RETRY_COUNT,
                error: Some("failed".into()),
                needs_rerun: false,
            }],
        };
        upsert_task(
            &mut queue,
            "p1",
            rel,
            FileChangeKind::Modified,
            None,
            read_meta(&root, rel).unwrap(),
            now_ms(),
        );

        assert_eq!(queue.tasks.len(), 1);
        assert_eq!(queue.tasks[0].status, FileChangeStatus::Failed);
        assert_eq!(queue.tasks[0].retry_count, MAX_RETRY_COUNT);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn deleted_task_keeps_previous_file_size_for_move_detection() {
        let mut queue = FileChangeQueue::default();
        let old = FileMeta {
            hash: Some("same".into()),
            size: 128,
            mtime_ms: 1,
        };
        upsert_task(
            &mut queue,
            "p1",
            "raw/sources/old.md",
            FileChangeKind::Deleted,
            Some(old),
            None,
            2,
        );

        assert_eq!(queue.tasks[0].size, Some(128));
        assert_eq!(queue.tasks[0].hash_before.as_deref(), Some("same"));
    }

    #[test]
    fn watch_rules_exclude_temporary_and_app_dirs() {
        let config = default_watch_config();
        let rules = SourceWatchRules::new(&config);
        assert!(should_watch_rel("raw/sources/document.docx", &rules));
        assert!(should_watch_rel("wiki/concepts/topic.md", &rules));
        assert!(!should_watch_rel(
            ".llm-wiki/file-change-queue.json",
            &rules
        ));
        assert!(!should_watch_rel("raw/sources/~$Document.docx", &rules));
        assert!(!should_watch_rel(
            "raw/sources/.~lock.Document.odt#",
            &rules
        ));
        assert!(!should_watch_rel("raw/sources/Thumbs.db", &rules));
        assert!(!should_watch_rel("raw/sources/desktop.ini", &rules));
        assert!(!should_watch_rel("raw/sources/download.crdownload", &rules));
        assert!(!should_watch_rel(".vscode/settings.json", &rules));
        assert!(!should_watch_rel("wiki/media/image.png", &rules));
    }

    #[test]
    fn source_watch_config_filters_raw_source_extensions_and_dirs() {
        let config = SourceWatchConfig {
            include_extensions: vec!["md".into(), "pdf".into()],
            exclude_dirs: vec!["drafts".into(), "subdir/drafts".into()],
            exclude_globs: vec!["*.private.*".into()],
            ..SourceWatchConfig::default()
        };
        let config = normalize_source_watch_config(Some(config));
        let rules = SourceWatchRules::new(&config);

        assert!(should_watch_rel("raw/sources/final.md", &rules));
        assert!(!should_watch_rel("raw/sources/data.json", &rules));
        assert!(!should_watch_rel("raw/sources/drafts/final.md", &rules));
        assert!(!should_watch_rel(
            "raw/sources/subdir/drafts/final.md",
            &rules
        ));
        assert!(!should_watch_rel("raw/sources/report.private.md", &rules));
        assert!(should_watch_rel("wiki/index.md", &rules));
    }

    #[test]
    fn source_watch_config_skips_oversized_raw_sources() {
        let root = temp_root("max-size");
        let rel = "raw/sources/large.md";
        fs::write(root.join(rel), vec![b'x'; 2 * 1024 * 1024]).unwrap();
        let config = SourceWatchConfig {
            max_file_size_mb: 1,
            ..SourceWatchConfig::default()
        };
        let config = normalize_source_watch_config(Some(config));
        let rules = SourceWatchRules::new(&config);

        assert_eq!(
            relative_watch_path(&root, &root.join(rel), &rules, None),
            None
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn source_watch_defaults_are_loaded_from_shared_json_and_tolerate_missing_fields() {
        let default = SourceWatchConfig::default();
        assert!(default.include_extensions.contains(&"md".to_string()));
        assert!(default.exclude_dirs.contains(&".git".to_string()));

        let partial: SourceWatchConfig =
            serde_json::from_str(r#"{"enabled":false,"includeExtensions":["md"]}"#).unwrap();
        assert!(!partial.enabled);
        assert!(partial.auto_ingest);
        assert!(partial.exclude_dirs.contains(&".git".to_string()));
    }

    #[test]
    fn wildcard_match_is_unicode_character_based() {
        assert!(wildcard_match("?稿.md", "草稿.md"));
        assert!(wildcard_match("草*.md", "草稿文件.md"));
        assert!(!wildcard_match("??.md", "草稿文件.md"));
    }

    #[test]
    fn normalize_rel_path_tolerates_current_dir_segments() {
        let path = Path::new("raw").join(".").join("sources").join("doc.md");
        assert_eq!(
            normalize_rel_path(&path),
            Some("raw/sources/doc.md".to_string())
        );
    }

    #[test]
    fn queue_lock_recovers_after_poison() {
        let root = temp_root("poison");
        let lock = queue_lock_for(&root);
        let _ = std::thread::spawn(move || {
            let _guard = lock.lock().unwrap();
            panic!("poison file sync lock");
        })
        .join();

        let result = with_queue_lock(&root, || Ok(42));
        assert_eq!(result.unwrap(), 42);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn concurrent_enqueue_paths_do_not_drop_tasks() {
        let root = temp_root("concurrent");
        ensure_sync_dir(&root).unwrap();
        let mut handles = Vec::new();
        for i in 0..16 {
            let root = root.clone();
            let rel = format!("raw/sources/{i}.md");
            fs::write(root.join(&rel), format!("content {i}")).unwrap();
            handles.push(std::thread::spawn(move || {
                enqueue_paths(&root, "p1", BTreeSet::from([rel])).unwrap();
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let queue = with_queue_lock(&root, || read_queue(&root)).unwrap();
        assert_eq!(queue.tasks.len(), 16);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn path_key_is_stable_after_leaf_deletion() {
        let root = temp_root("path-key");
        let path = root.join("raw/sources/a.md");
        fs::write(&path, "content").unwrap();
        let before = path_key(&path);
        fs::remove_file(&path).unwrap();
        let after = path_key(&path);

        assert_eq!(before, after);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg(windows)]
    fn windows_path_key_is_case_insensitive() {
        assert_eq!(
            normalize_path_key(Path::new(r"C:\Proj\raw\sources\File.md")),
            normalize_path_key(Path::new(r"c:\proj\RAW\sources\file.md"))
        );
    }

    #[test]
    fn process_queue_updates_snapshot_and_removes_done_tasks() {
        let root = temp_root("process-e2e");
        let rel = "raw/sources/a.md";
        fs::write(root.join(rel), "content").unwrap();

        ensure_sync_dir(&root).unwrap();
        enqueue_paths(&root, "p1", BTreeSet::from([rel.to_string()])).unwrap();

        let mut queue_emits = 0;
        let mut changed_emits = 0;
        process_queue_inner(
            &root,
            "p1",
            |_| queue_emits += 1,
            |tasks| {
                if !tasks.is_empty() {
                    changed_emits += 1;
                }
            },
        )
        .unwrap();

        let queue = with_queue_lock(&root, || read_queue(&root)).unwrap();
        let snapshot = with_queue_lock(&root, || read_snapshot(&root)).unwrap();
        assert!(queue.tasks.is_empty());
        assert!(snapshot.files.contains_key(rel));
        assert!(queue_emits >= 1);
        assert_eq!(changed_emits, 1);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn process_queue_flushes_changed_tasks_before_returning_error() {
        let root = temp_root("flush-on-error");
        ensure_sync_dir(&root).unwrap();
        let rels = (0..26)
            .map(|i| {
                let rel = format!("raw/sources/{i}.md");
                fs::write(root.join(&rel), format!("content {i}")).unwrap();
                rel
            })
            .collect::<BTreeSet<_>>();
        enqueue_paths(&root, "p1", rels).unwrap();

        let snapshot_path = root.join(SNAPSHOT_FILE);
        let mut queue_emits = 0;
        let mut changed_count = 0;
        let result = process_queue_inner(
            &root,
            "p1",
            |_| {
                queue_emits += 1;
                if queue_emits == 2 {
                    fs::remove_file(&snapshot_path).unwrap();
                    fs::create_dir_all(&snapshot_path).unwrap();
                }
            },
            |tasks| changed_count += tasks.len(),
        );

        assert!(result.is_err());
        assert_eq!(changed_count, QUEUE_EMIT_EVERY);

        let _ = fs::remove_dir_all(root);
    }

    fn enqueue_new_files(root: &Path, names: &[&str]) -> Vec<String> {
        ensure_sync_dir(root).unwrap();
        let rels = names
            .iter()
            .map(|name| format!("raw/sources/{name}.md"))
            .collect::<Vec<_>>();
        for rel in &rels {
            fs::write(root.join(rel), format!("content of {rel}")).unwrap();
        }
        enqueue_paths(root, "p1", rels.iter().cloned().collect()).unwrap();
        rels
    }

    fn paths_of(tasks: &[FileChangeTask]) -> Vec<&str> {
        tasks.iter().map(|task| task.path.as_str()).collect()
    }

    #[test]
    fn process_queue_reruns_tasks_changed_while_their_chunk_is_processing() {
        let root = temp_root("chunk-rerun");
        let rels = enqueue_new_files(&root, &["a", "b", "c"]);
        let late = "raw/sources/late.md";

        let mut first = true;
        let changed = process_queue_inner(
            &root,
            "p1",
            |queue| {
                if !std::mem::take(&mut first) {
                    return;
                }
                assert!(queue
                    .tasks
                    .iter()
                    .all(|task| task.status == FileChangeStatus::Processing));
                for content in ["second", "third"] {
                    fs::write(root.join(&rels[1]), content).unwrap();
                    enqueue_paths(&root, "p1", BTreeSet::from([rels[1].clone()])).unwrap();
                }
                fs::write(root.join(late), "late").unwrap();
                enqueue_paths(&root, "p1", BTreeSet::from([late.to_string()])).unwrap();
            },
            |_| {},
        )
        .unwrap();

        assert_eq!(paths_of(&changed), [&rels[0], &rels[2], &rels[1], late]);
        assert!(read_queue(&root).unwrap().tasks.is_empty());
        let snapshot = read_snapshot(&root).unwrap();
        for rel in rels.iter().map(String::as_str).chain([late]) {
            assert_eq!(
                snapshot.files[rel].hash,
                read_meta(&root, rel).unwrap().unwrap().hash
            );
        }

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn enqueue_reruns_processing_task_whose_file_was_put_back() {
        let root = temp_root("chunk-put-back");
        let rels = enqueue_new_files(&root, &["a", "b"]);
        let mut queue = read_queue(&root).unwrap();
        for task in &mut queue.tasks {
            task.status = FileChangeStatus::Processing;
            task.updated_at = 1;
        }
        write_queue(&root, &queue).unwrap();

        // Gone again, as the snapshot (which never had it) already says.
        fs::remove_file(root.join(&rels[0])).unwrap();
        enqueue_paths(&root, "p1", BTreeSet::from([rels[0].clone()])).unwrap();

        let tasks = read_queue(&root).unwrap().tasks;
        assert!(tasks[0].needs_rerun && tasks[0].updated_at > 1);
        assert!(!tasks[1].needs_rerun);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn process_queue_releases_chunk_when_snapshot_cannot_be_written() {
        let root = temp_root("chunk-release");
        let rels = enqueue_new_files(&root, &["a", "b", "c"]);
        let snapshot_path = root.join(SNAPSHOT_FILE);
        fs::create_dir_all(&snapshot_path).unwrap();

        let mut reported = 0;
        let result = process_queue_inner(&root, "p1", |_| {}, |tasks| reported += tasks.len());
        assert!(result.is_err());
        assert_eq!(reported, 0);
        let queue = read_queue(&root).unwrap();
        assert_eq!(queue.tasks.len(), rels.len());
        assert!(queue
            .tasks
            .iter()
            .all(|task| task.status == FileChangeStatus::Pending && task.retry_count == 0));

        fs::remove_dir(&snapshot_path).unwrap();
        let changed = process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();
        assert_eq!(paths_of(&changed), rels);
        assert!(read_queue(&root).unwrap().tasks.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn process_queue_redoes_chunk_interrupted_between_snapshot_and_queue_writes() {
        let root = temp_root("chunk-crash");
        let rels = enqueue_new_files(&root, &["a", "b"]);
        let mut queue = read_queue(&root).unwrap();
        for task in &mut queue.tasks {
            task.status = FileChangeStatus::Processing;
        }
        write_queue(&root, &queue).unwrap();
        sync_snapshot_paths(&root, rels.iter().cloned().collect()).unwrap();

        reset_processing_tasks(&root, "p1").unwrap();
        let changed = process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();

        assert_eq!(paths_of(&changed), rels);
        assert!(read_queue(&root).unwrap().tasks.is_empty());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn process_queue_handles_repeated_ids_and_leaves_other_projects_alone() {
        let root = temp_root("chunk-duplicates");
        let rels = enqueue_new_files(&root, &["a", "b"]);
        let mut queue = read_queue(&root).unwrap();
        let same_id = queue.tasks[0].clone();
        let mut same_path = queue.tasks[0].clone();
        same_path.id = "same-path".into();
        let mut other = queue.tasks[1].clone();
        other.id = "other".into();
        other.project_id = "p2".into();
        queue.tasks.extend([same_id, same_path, other]);
        write_queue(&root, &queue).unwrap();

        let changed = process_queue_inner(
            &root,
            "p1",
            |queue| {
                let mut seen_ids = BTreeSet::new();
                for task in queue
                    .tasks
                    .iter()
                    .filter(|t| t.project_id == "p1" && t.status == FileChangeStatus::Processing)
                {
                    assert!(
                        seen_ids.insert(task.id.clone()),
                        "duplicate Processing id in same chunk: {}",
                        task.id
                    );
                }
            },
            |_| {},
        )
        .unwrap();

        assert_eq!(paths_of(&changed), [&rels[0], &rels[1], &rels[0], &rels[0]]);
        let left = read_queue(&root).unwrap().tasks;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "other");
        assert_eq!(left[0].status, FileChangeStatus::Pending);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg(unix)]
    fn process_queue_failed_file_does_not_hold_back_its_chunk() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("chunk-failure");
        let rels = enqueue_new_files(&root, &["a", "b", "c"]);
        fs::set_permissions(root.join(&rels[1]), fs::Permissions::from_mode(0o000)).unwrap();

        let changed = process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();

        assert_eq!(paths_of(&changed), rels);
        let queue = read_queue(&root).unwrap();
        assert_eq!(paths_of(&queue.tasks), [&rels[1]]);
        assert_eq!(queue.tasks[0].status, FileChangeStatus::Failed);
        assert_eq!(queue.tasks[0].retry_count, 1);
        let snapshot = read_snapshot(&root).unwrap();
        assert!(!snapshot.files.contains_key(&rels[1]));
        assert!(snapshot.files.contains_key(&rels[2]));

        let _ = fs::set_permissions(root.join(&rels[1]), fs::Permissions::from_mode(0o644));
        let _ = fs::remove_dir_all(root);
    }

    struct SeededRng(u64);

    impl SeededRng {
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn below(&mut self, bound: usize) -> usize {
            (self.next_u64() % bound as u64) as usize
        }
    }

    fn set_file_state(root: &Path, rel: &str, content: Option<&str>) {
        let path = root.join(rel);
        match content {
            Some(text) => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                #[cfg(unix)]
                if path.exists() {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
                }
                fs::write(&path, text).unwrap();
            }
            None => {
                let _ = fs::remove_file(&path);
            }
        }
    }

    fn assert_snapshot_matches_disk(root: &Path, paths: &[String], skip: &BTreeSet<String>) {
        let snapshot = read_snapshot(root).unwrap();
        for rel in paths {
            if skip.contains(rel) {
                continue;
            }
            let disk = read_meta(root, rel).unwrap();
            let snap = snapshot.files.get(rel);
            assert_eq!(
                snap.map(|m| (&m.hash, m.size)),
                disk.as_ref().map(|m| (&m.hash, m.size)),
                "snapshot/disk mismatch for {rel}"
            );
        }
    }

    #[test]
    fn fv_bounded_put_back_and_mid_processing_interleavings() {
        // Bounded check for the put-back and mid-processing rerun invariant:
        // all 3 (initial -> interim) file transitions x 4 interleavings x
        // 4 chunk contexts = 48 exhaustive cases on the real queue functions.
        #[derive(Clone, Copy, Debug)]
        enum Interleaving {
            SameMsEditAfterHash,
            SameMsPutBackAfterHash,
            PutBackRacingSnapshotCommit,
            SameMsReadErrorWithRerun,
        }

        #[derive(Clone, Copy, Debug)]
        enum ChunkContext {
            Alone,
            WithCleanNeighbor,
            WithUnreadableNeighbor,
            WithDuplicateIdOtherProject,
        }

        let transitions: [(Option<&str>, Option<&str>); 3] = [
            (None, Some("interim-v2")),
            (Some("base-v1"), Some("interim-v2")),
            (Some("base-v1"), None),
        ];
        let interleavings = [
            Interleaving::SameMsEditAfterHash,
            Interleaving::SameMsPutBackAfterHash,
            Interleaving::PutBackRacingSnapshotCommit,
            Interleaving::SameMsReadErrorWithRerun,
        ];
        let contexts = [
            ChunkContext::Alone,
            ChunkContext::WithCleanNeighbor,
            ChunkContext::WithUnreadableNeighbor,
            ChunkContext::WithDuplicateIdOtherProject,
        ];

        let target = "raw/sources/target.md".to_string();
        let neighbor = "raw/sources/neighbor.md".to_string();
        let mut cases_run = 0_usize;

        for (t_idx, (initial, interim)) in transitions.iter().enumerate() {
            for (i_idx, &interleaving) in interleavings.iter().enumerate() {
                for (c_idx, &context) in contexts.iter().enumerate() {
                    cases_run += 1;
                    let root = temp_root(&format!("fv-putback-{t_idx}-{i_idx}-{c_idx}"));
                    ensure_sync_dir(&root).unwrap();

                    set_file_state(&root, &target, *initial);
                    if initial.is_some() {
                        sync_snapshot_paths(&root, BTreeSet::from([target.clone()])).unwrap();
                    }

                    let mut tracked = vec![target.clone()];
                    set_file_state(&root, &target, *interim);
                    let mut to_enqueue = BTreeSet::from([target.clone()]);
                    if matches!(
                        context,
                        ChunkContext::WithCleanNeighbor | ChunkContext::WithUnreadableNeighbor
                    ) {
                        set_file_state(&root, &neighbor, Some("neighbor-v1"));
                        to_enqueue.insert(neighbor.clone());
                        tracked.push(neighbor.clone());
                    }
                    enqueue_paths(&root, "p1", to_enqueue).unwrap();

                    let mut other_task_before: Option<FileChangeTask> = None;
                    if matches!(context, ChunkContext::WithDuplicateIdOtherProject) {
                        let mut queue = read_queue(&root).unwrap();
                        let mut other = queue.tasks[0].clone();
                        other.project_id = "p2".into();
                        other.status = FileChangeStatus::Processing;
                        other.needs_rerun = true;
                        other_task_before = Some(other.clone());
                        queue.tasks.insert(0, other);
                        write_queue(&root, &queue).unwrap();
                    }

                    let (picked, _) = pick_chunk(&root, "p1").unwrap();
                    let picked_target_updated_at = picked
                        .iter()
                        .find(|t| t.path == target)
                        .unwrap_or_else(|| panic!("case {cases_run}: target must be picked"))
                        .updated_at;

                    #[cfg(unix)]
                    if matches!(context, ChunkContext::WithUnreadableNeighbor) {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(
                            root.join(&neighbor),
                            fs::Permissions::from_mode(0o000),
                        )
                        .unwrap();
                    }

                    let mut results = picked
                        .iter()
                        .map(|task| {
                            if task.path == target
                                && matches!(interleaving, Interleaving::SameMsReadErrorWithRerun)
                            {
                                Err("simulated transient read error".into())
                            } else if task.path == neighbor
                                && matches!(context, ChunkContext::WithUnreadableNeighbor)
                            {
                                #[cfg(unix)]
                                {
                                    read_meta(&root, &task.path)
                                }
                                #[cfg(not(unix))]
                                {
                                    Err("simulated unreadable neighbor".into())
                                }
                            } else {
                                read_meta(&root, &task.path)
                            }
                        })
                        .collect::<Vec<_>>();

                    let pin_same_ms = |root: &Path| {
                        let mut q = read_queue(root).unwrap();
                        if let Some(t) = q
                            .tasks
                            .iter_mut()
                            .find(|t| t.project_id == "p1" && t.path == target)
                        {
                            t.updated_at = picked_target_updated_at;
                        }
                        write_queue(root, &q).unwrap();
                    };

                    let expected_target = match interleaving {
                        Interleaving::SameMsEditAfterHash => {
                            set_file_state(&root, &target, Some("final-v3"));
                            enqueue_paths(&root, "p1", BTreeSet::from([target.clone()])).unwrap();
                            pin_same_ms(&root);
                            let (finished, _) =
                                commit_chunk(&root, "p1", &picked, std::mem::take(&mut results))
                                    .unwrap();
                            assert!(
                                !finished.iter().any(|t| t.path == target),
                                "case {cases_run}: rerun target must not finish with stale hash"
                            );
                            Some("final-v3")
                        }
                        Interleaving::SameMsPutBackAfterHash => {
                            set_file_state(&root, &target, *initial);
                            enqueue_paths(&root, "p1", BTreeSet::from([target.clone()])).unwrap();
                            pin_same_ms(&root);
                            let (finished, _) =
                                commit_chunk(&root, "p1", &picked, std::mem::take(&mut results))
                                    .unwrap();
                            assert!(
                                !finished.iter().any(|t| t.path == target),
                                "case {cases_run}: put-back target must not finish with interim hash"
                            );
                            *initial
                        }
                        Interleaving::PutBackRacingSnapshotCommit => {
                            set_file_state(&root, &target, *initial);
                            let (snap_before, snap_gen) = with_queue_lock(&root, || {
                                Ok((
                                    read_snapshot(&root)?,
                                    SNAPSHOT_WRITE_GEN.load(Ordering::SeqCst),
                                ))
                            })
                            .unwrap();
                            let (changes, unchanged) = collect_path_changes(
                                &root,
                                &snap_before,
                                BTreeSet::from([target.clone()]),
                            )
                            .unwrap();
                            assert!(changes.is_empty() && unchanged.len() == 1);
                            commit_chunk(&root, "p1", &picked, std::mem::take(&mut results))
                                .unwrap();
                            commit_enqueued_paths(&root, "p1", snap_gen, changes, unchanged)
                                .unwrap();
                            *initial
                        }
                        Interleaving::SameMsReadErrorWithRerun => {
                            set_file_state(&root, &target, Some("recovered-v3"));
                            enqueue_paths(&root, "p1", BTreeSet::from([target.clone()])).unwrap();
                            pin_same_ms(&root);
                            let (finished, queue_after) =
                                commit_chunk(&root, "p1", &picked, std::mem::take(&mut results))
                                    .unwrap();
                            assert!(!finished.iter().any(|t| t.path == target));
                            let target_task = queue_after
                                .tasks
                                .iter()
                                .find(|t| t.project_id == "p1" && t.path == target)
                                .unwrap();
                            assert_eq!(target_task.status, FileChangeStatus::Pending);
                            assert_eq!(target_task.retry_count, 0);
                            Some("recovered-v3")
                        }
                    };

                    process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();

                    let final_queue = read_queue(&root).unwrap();
                    let p1_tasks: Vec<&FileChangeTask> = final_queue
                        .tasks
                        .iter()
                        .filter(|t| t.project_id == "p1")
                        .collect();
                    let mut failed_paths = BTreeSet::new();
                    if matches!(context, ChunkContext::WithUnreadableNeighbor) {
                        assert_eq!(p1_tasks.len(), 1);
                        assert_eq!(p1_tasks[0].path, neighbor);
                        assert_eq!(p1_tasks[0].status, FileChangeStatus::Failed);
                        assert_eq!(p1_tasks[0].retry_count, 1);
                        failed_paths.insert(neighbor.clone());
                    } else {
                        assert!(
                            p1_tasks.is_empty(),
                            "case {cases_run}: p1 queue should be empty, got {p1_tasks:?}"
                        );
                    }

                    if let Some(other_before) = other_task_before {
                        let other_after = final_queue
                            .tasks
                            .iter()
                            .find(|t| t.project_id == "p2")
                            .expect("p2 task must remain");
                        assert_eq!(other_after.id, other_before.id);
                        assert_eq!(other_after.status, other_before.status);
                        assert_eq!(other_after.needs_rerun, other_before.needs_rerun);
                        assert_eq!(other_after.updated_at, other_before.updated_at);
                    }

                    assert_snapshot_matches_disk(&root, &tracked, &failed_paths);
                    let snap = read_snapshot(&root).unwrap();
                    assert_eq!(snap.files.contains_key(&target), expected_target.is_some());

                    #[cfg(unix)]
                    if matches!(context, ChunkContext::WithUnreadableNeighbor) {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(
                            root.join(&neighbor),
                            fs::Permissions::from_mode(0o644),
                        );
                    }
                    let _ = fs::remove_dir_all(root);
                }
            }
        }
        assert_eq!(cases_run, 48);
    }

    #[test]
    fn fv_bounded_failed_write_release_and_crash_recovery() {
        // Bounded check for failed-write task release and crash-between-writes
        // recovery: 7 (batch size, target chunk) pairs x 4 failure modes = 28
        // exhaustive cases on the real queue and snapshot code.
        #[derive(Clone, Copy, Debug)]
        enum FailureMode {
            SnapshotWriteFails,
            SnapshotWriteFailsWithRerunTask,
            CrashBetweenWritesReset,
            CrashBetweenWritesRelease,
        }

        let configs: [(usize, usize); 7] = [
            (1, 0),
            (2, 0),
            (25, 0),
            (26, 0),
            (26, 1),
            (51, 0),
            (51, 1),
        ];
        let modes = [
            FailureMode::SnapshotWriteFails,
            FailureMode::SnapshotWriteFailsWithRerunTask,
            FailureMode::CrashBetweenWritesReset,
            FailureMode::CrashBetweenWritesRelease,
        ];

        let mut cases_run = 0_usize;
        for (c_idx, &(count, target_chunk)) in configs.iter().enumerate() {
            for (m_idx, &mode) in modes.iter().enumerate() {
                cases_run += 1;
                let root = temp_root(&format!("fv-recovery-{c_idx}-{m_idx}"));
                ensure_sync_dir(&root).unwrap();

                let rels: Vec<String> = (0..count)
                    .map(|i| format!("raw/sources/f{i:03}.md"))
                    .collect();
                for (i, rel) in rels.iter().enumerate() {
                    fs::write(root.join(rel), format!("body {i}")).unwrap();
                }
                enqueue_paths(&root, "p1", rels.iter().cloned().collect()).unwrap();

                let prior_done = target_chunk * QUEUE_EMIT_EVERY;
                let snapshot_path = root.join(SNAPSHOT_FILE);

                match mode {
                    FailureMode::SnapshotWriteFails => {
                        let target_id = read_queue(&root).unwrap().tasks[prior_done].id.clone();
                        let mut queue = read_queue(&root).unwrap();
                        let mut other = queue.tasks[prior_done].clone();
                        other.project_id = "p2".into();
                        other.status = FileChangeStatus::Processing;
                        other.needs_rerun = true;
                        queue.tasks.push(other.clone());
                        write_queue(&root, &queue).unwrap();

                        let saved_snapshot = root.join("saved-snapshot.json");
                        let mut emits = 0_usize;
                        let mut reported_before_err = 0_usize;
                        let fail_on_emit = target_chunk + 1;
                        let err = process_queue_inner(
                            &root,
                            "p1",
                            |_| {
                                emits += 1;
                                if emits == fail_on_emit {
                                    if snapshot_path.exists() {
                                        fs::rename(&snapshot_path, &saved_snapshot).unwrap();
                                    }
                                    fs::create_dir_all(&snapshot_path).unwrap();
                                }
                            },
                            |tasks| reported_before_err += tasks.len(),
                        );
                        assert!(err.is_err(), "case {cases_run}: expected snapshot write error");
                        assert_eq!(reported_before_err, prior_done);

                        let queue_after = read_queue(&root).unwrap();
                        let p1_left: Vec<&FileChangeTask> = queue_after
                            .tasks
                            .iter()
                            .filter(|t| t.project_id == "p1")
                            .collect();
                        assert_eq!(p1_left.len(), count - prior_done);
                        assert!(p1_left.iter().all(|t| {
                            t.status == FileChangeStatus::Pending
                                && t.retry_count == 0
                                && !t.needs_rerun
                        }));
                        let p2_after = queue_after
                            .tasks
                            .iter()
                            .find(|t| t.project_id == "p2" && t.id == target_id)
                            .unwrap();
                        assert_eq!(p2_after.status, FileChangeStatus::Processing);
                        assert!(p2_after.needs_rerun);

                        fs::remove_dir(&snapshot_path).unwrap();
                        if saved_snapshot.exists() {
                            fs::rename(&saved_snapshot, &snapshot_path).unwrap();
                        }
                        let recovered = process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();
                        assert_eq!(recovered.len(), count - prior_done);
                        assert!(read_queue(&root)
                            .unwrap()
                            .tasks
                            .iter()
                            .all(|t| t.project_id != "p1"));
                        assert_snapshot_matches_disk(&root, &rels, &BTreeSet::new());
                    }
                    FailureMode::SnapshotWriteFailsWithRerunTask => {
                        for _ in 0..target_chunk {
                            let (picked, _) = pick_chunk(&root, "p1").unwrap();
                            let results = picked
                                .iter()
                                .map(|t| read_meta(&root, &t.path))
                                .collect();
                            commit_chunk(&root, "p1", &picked, results).unwrap();
                        }
                        let (picked, _) = pick_chunk(&root, "p1").unwrap();
                        let results = picked
                            .iter()
                            .map(|t| read_meta(&root, &t.path))
                            .collect::<Vec<_>>();
                        fs::write(root.join(&picked[0].path), "edited-while-processing").unwrap();
                        enqueue_paths(&root, "p1", BTreeSet::from([picked[0].path.clone()]))
                            .unwrap();

                        if picked.len() >= 2 {
                            let saved_snapshot = root.join("saved-snapshot.json");
                            if snapshot_path.exists() {
                                fs::rename(&snapshot_path, &saved_snapshot).unwrap();
                            }
                            fs::create_dir_all(&snapshot_path).unwrap();
                            let err = commit_chunk(&root, "p1", &picked, results);
                            assert!(err.is_err());
                            fs::remove_dir(&snapshot_path).unwrap();
                            if saved_snapshot.exists() {
                                fs::rename(&saved_snapshot, &snapshot_path).unwrap();
                            }
                        } else {
                            // A lone rerun task skips the snapshot write, so exercise
                            // release_tasks directly on that Processing + needs_rerun task.
                            with_queue_lock(&root, || release_tasks(&root, &picked)).unwrap();
                        }

                        let queue_after = read_queue(&root).unwrap();
                        assert_eq!(queue_after.tasks.len(), count - prior_done);
                        assert!(queue_after.tasks.iter().all(|t| {
                            t.status == FileChangeStatus::Pending
                                && t.retry_count == 0
                                && !t.needs_rerun
                        }));

                        let recovered = process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();
                        assert_eq!(recovered.len(), count - prior_done);
                        assert!(read_queue(&root).unwrap().tasks.is_empty());
                        assert_snapshot_matches_disk(&root, &rels, &BTreeSet::new());
                    }
                    FailureMode::CrashBetweenWritesReset
                    | FailureMode::CrashBetweenWritesRelease => {
                        for _ in 0..target_chunk {
                            let (picked, _) = pick_chunk(&root, "p1").unwrap();
                            let results = picked
                                .iter()
                                .map(|t| read_meta(&root, &t.path))
                                .collect();
                            commit_chunk(&root, "p1", &picked, results).unwrap();
                        }
                        let (picked, _) = pick_chunk(&root, "p1").unwrap();
                        let metas = picked
                            .iter()
                            .map(|t| (t.path.clone(), read_meta(&root, &t.path).unwrap()))
                            .collect::<Vec<_>>();
                        with_queue_lock(&root, || write_metas_to_snapshot(&root, metas)).unwrap();

                        if matches!(mode, FailureMode::CrashBetweenWritesReset) {
                            with_queue_lock(&root, || reset_processing_tasks(&root, "p1")).unwrap();
                        } else {
                            with_queue_lock(&root, || release_tasks(&root, &picked)).unwrap();
                        }
                        assert!(read_queue(&root)
                            .unwrap()
                            .tasks
                            .iter()
                            .all(|t| t.status == FileChangeStatus::Pending));

                        let recovered = process_queue_inner(&root, "p1", |_| {}, |_| {}).unwrap();
                        assert_eq!(recovered.len(), count - prior_done);
                        assert!(read_queue(&root).unwrap().tasks.is_empty());
                        assert_snapshot_matches_disk(&root, &rels, &BTreeSet::new());
                    }
                }

                let _ = fs::remove_dir_all(root);
            }
        }
        assert_eq!(cases_run, 28);
    }

    #[test]
    fn fv_property_chunked_queue_convergence_and_isolation() {
        // Seeded property test for chunked queue convergence, failure
        // isolation, duplicate-id safety, and cross-project isolation.
        const SEED: u64 = 0x4c4c_5749_4b49_5155;
        let cases: usize = std::env::var("FILE_SYNC_FV_CASES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(100);
        let mut rng = SeededRng(SEED);
        let edge_counts = [0_usize, 1, 24, 25, 26, 49, 50, 51];
        let dirs = ["raw/sources/", "wiki/", "raw/sources/目录 é/"];

        for case_idx in 0..cases {
            let file_count = if case_idx < edge_counts.len() {
                edge_counts[case_idx]
            } else {
                rng.below(61)
            };
            let root = temp_root(&format!("fv-prop-{case_idx}"));
            ensure_sync_dir(&root).unwrap();

            let paths: Vec<String> = (0..file_count)
                .map(|i| format!("{}f{i:03}.md", dirs[i % dirs.len()]))
                .collect();

            let make_text = |r: &mut SeededRng| -> String {
                match r.below(6) {
                    0 => String::new(),
                    1 => "no newline".into(),
                    2 => "crlf\r\nline\r\n".into(),
                    3 => "ünïcödé 文件\n".into(),
                    n => format!("content-{n}-{}\n", r.below(10_000)),
                }
            };

            let mut baseline: Vec<Option<String>> = Vec::with_capacity(file_count);
            for path in &paths {
                if rng.below(3) > 0 {
                    let text = make_text(&mut rng);
                    set_file_state(&root, path, Some(&text));
                    baseline.push(Some(text));
                } else {
                    baseline.push(None);
                }
            }
            if !paths.is_empty() {
                sync_snapshot_paths(&root, paths.iter().cloned().collect()).unwrap();
            }

            let mut initial_changed = BTreeSet::new();
            for (i, path) in paths.iter().enumerate() {
                match rng.below(5) {
                    0 => {
                        set_file_state(&root, path, None);
                        if baseline[i].is_some() {
                            initial_changed.insert(path.clone());
                        }
                    }
                    1 => {}
                    _ => {
                        let text = make_text(&mut rng);
                        set_file_state(&root, path, Some(&text));
                        if baseline[i].as_deref() != Some(text.as_str()) {
                            initial_changed.insert(path.clone());
                        }
                    }
                }
            }

            if !paths.is_empty() {
                enqueue_paths(&root, "p1", paths.iter().cloned().collect()).unwrap();
            }

            let mut p2_snapshot = Vec::<FileChangeTask>::new();
            {
                let mut queue = read_queue(&root).unwrap();
                let mut p2_task = FileChangeTask {
                    id: queue
                        .tasks
                        .first()
                        .map(|t| t.id.clone())
                        .unwrap_or_else(|| "p2-only".into()),
                    project_id: "p2".into(),
                    path: "raw/sources/other-project.md".into(),
                    kind: FileChangeKind::Modified,
                    status: FileChangeStatus::Pending,
                    hash_before: None,
                    hash_after: Some("abc".into()),
                    size: Some(3),
                    mtime_ms: Some(1),
                    created_at: 1,
                    updated_at: 1,
                    retry_count: 0,
                    error: None,
                    needs_rerun: false,
                };
                if case_idx % 3 == 0 {
                    p2_task.status = FileChangeStatus::Processing;
                    p2_task.needs_rerun = true;
                }
                p2_snapshot.push(p2_task.clone());
                queue.tasks.insert(0, p2_task);

                if case_idx % 4 == 0 && queue.tasks.len() >= 2 {
                    let dup = queue.tasks[1].clone();
                    queue.tasks.push(dup);
                }
                write_queue(&root, &queue).unwrap();
            }

            let mut unreadable = BTreeSet::<String>::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                for path in &initial_changed {
                    let full = root.join(path);
                    if full.exists() && rng.below(10) == 0 {
                        fs::set_permissions(&full, fs::Permissions::from_mode(0o000)).unwrap();
                        unreadable.insert(path.clone());
                    }
                }
            }

            let mut mid_ops: Vec<(usize, Option<String>)> = Vec::new();
            if file_count > 0 {
                let n_ops = rng.below(5);
                for _ in 0..n_ops {
                    let idx = rng.below(file_count);
                    if unreadable.contains(&paths[idx]) {
                        continue;
                    }
                    let next = match rng.below(3) {
                        0 => baseline[idx].clone(),
                        1 => None,
                        _ => Some(make_text(&mut rng)),
                    };
                    mid_ops.push((idx, next));
                }
            }
            let late_path = "raw/sources/late-mid-run.md".to_string();
            let add_late = case_idx % 2 == 1;
            let mut all_tracked = paths.clone();

            let mut injected = false;
            let mut reported = Vec::<FileChangeTask>::new();
            let returned = process_queue_inner(
                &root,
                "p1",
                |queue| {
                    let mut seen_ids = BTreeSet::new();
                    for task in queue
                        .tasks
                        .iter()
                        .filter(|t| t.project_id == "p1" && t.status == FileChangeStatus::Processing)
                    {
                        assert!(
                            seen_ids.insert(task.id.clone()),
                            "case {case_idx}: duplicate Processing id in same chunk: {}",
                            task.id
                        );
                    }
                    if injected
                        || !queue.tasks.iter().any(|t| {
                            t.project_id == "p1" && t.status == FileChangeStatus::Processing
                        })
                    {
                        return;
                    }
                    injected = true;
                    let mut to_enqueue = BTreeSet::new();
                    for (idx, content) in &mid_ops {
                        set_file_state(&root, &paths[*idx], content.as_deref());
                        to_enqueue.insert(paths[*idx].clone());
                    }
                    if add_late {
                        set_file_state(&root, &late_path, Some("late-content"));
                        to_enqueue.insert(late_path.clone());
                    }
                    if !to_enqueue.is_empty() {
                        enqueue_paths(&root, "p1", to_enqueue).unwrap();
                    }
                },
                |tasks| reported.extend(tasks),
            )
            .unwrap();
            if injected && add_late {
                all_tracked.push(late_path.clone());
            }

            assert_eq!(
                returned.len(),
                reported.len(),
                "case {case_idx}: returned and on_changed counts must match"
            );

            let final_queue = read_queue(&root).unwrap();
            let mut failed_in_queue = BTreeSet::new();
            for task in final_queue.tasks.iter().filter(|t| t.project_id == "p1") {
                assert_eq!(
                    task.status,
                    FileChangeStatus::Failed,
                    "case {case_idx}: non-failed p1 task left in queue: {task:?}"
                );
                assert!(task.retry_count >= 1 && task.error.is_some());
                failed_in_queue.insert(task.path.clone());
            }
            assert_eq!(
                failed_in_queue, unreadable,
                "case {case_idx}: failed task set must match unreadable files"
            );

            let p2_after: Vec<&FileChangeTask> = final_queue
                .tasks
                .iter()
                .filter(|t| t.project_id == "p2")
                .collect();
            assert_eq!(p2_after.len(), p2_snapshot.len());
            assert_eq!(p2_after[0].id, p2_snapshot[0].id);
            assert_eq!(p2_after[0].status, p2_snapshot[0].status);
            assert_eq!(p2_after[0].needs_rerun, p2_snapshot[0].needs_rerun);
            assert_eq!(p2_after[0].retry_count, p2_snapshot[0].retry_count);
            assert_eq!(p2_after[0].updated_at, p2_snapshot[0].updated_at);

            assert_snapshot_matches_disk(&root, &all_tracked, &unreadable);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                for path in &unreadable {
                    let _ = fs::set_permissions(
                        root.join(path),
                        fs::Permissions::from_mode(0o644),
                    );
                }
            }
            let _ = fs::remove_dir_all(root);
        }
    }
}
