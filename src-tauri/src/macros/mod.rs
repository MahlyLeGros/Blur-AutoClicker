//! TinyTask-style macros: record mouse and keyboard input, then replay it.
//!
//! - `model`: file format and recording buffer (pure, tested)
//! - `playback`: playback options and rules (pure, tested)
//! - `guard`: anti-cheat blocklist (pure, tested)
//! - `recorder` / `player` / `native`: the Windows side
//! - this file: the controller the Tauri commands talk to

pub mod guard;
pub mod model;
mod native;
pub mod playback;
mod player;
mod recorder;

use crate::error::{poisoned_inner, AppError, AppResult};
use crate::ClickerState;
use model::Macro;
use playback::PlaybackOptions;
use player::{PlayOutcome, PlayerHandle};
use recorder::RecorderHandle;
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub const STATUS_EVENT: &str = "macro-status";
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MacroState {
    Idle,
    Recording,
    Playing,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroStatus {
    pub state: MacroState,
    pub has_macro: bool,
    pub event_count: usize,
    pub duration_ms: u64,
    pub run: u32,
    pub message: Option<String>,
}

#[derive(Default)]
struct Controller {
    recorder: Option<RecorderHandle>,
    player: Option<PlayerHandle>,
    current: Option<Arc<Macro>>,
    run: u32,
    message: Option<String>,
}

static CTRL: Mutex<Option<Controller>> = Mutex::new(None);
/// Bumped on every start, so an old watcher thread exits on its own.
static SESSION_GEN: AtomicU64 = AtomicU64::new(0);

fn with_ctrl<R>(f: impl FnOnce(&mut Controller) -> R) -> R {
    let mut guard = CTRL.lock().unwrap_or_else(poisoned_inner);
    f(guard.get_or_insert_with(Controller::default))
}

fn status_of(c: &Controller) -> MacroStatus {
    let state = if c.recorder.is_some() {
        MacroState::Recording
    } else if c.player.is_some() {
        MacroState::Playing
    } else {
        MacroState::Idle
    };
    let (event_count, duration_ms) = match state {
        MacroState::Recording => (recorder::event_count(), 0),
        _ => c
            .current
            .as_ref()
            .map_or((0, 0), |m| (m.events.len(), m.duration_us / 1000)),
    };
    MacroStatus {
        state,
        has_macro: c.current.as_ref().is_some_and(|m| !m.is_empty()),
        event_count,
        duration_ms,
        run: c.run,
        message: c.message.clone(),
    }
}

pub fn current_status() -> MacroStatus {
    with_ctrl(|c| status_of(c))
}

fn emit(app: &AppHandle) {
    let _ = app.emit(STATUS_EVENT, current_status());
}

// ---------------------------------------------------------------------------
// Anti-cheat blocklist

pub fn blocklist_path(app: &AppHandle) -> AppResult<PathBuf> {
    if crate::portable::is_portable() {
        if let Some(dir) = crate::portable::data_dir() {
            return Ok(dir.join(guard::BLOCKLIST_FILE_NAME));
        }
    }
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(guard::BLOCKLIST_FILE_NAME))
        .map_err(|err| AppError::State(format!("app data directory unavailable: {err}")))
}

/// Reads the user's blocklist, creating it with the defaults the first time.
/// If the file cannot be read, the built-in defaults apply.
pub fn load_blocklist(app: &AppHandle) -> HashSet<String> {
    let defaults = || guard::parse_blocklist(&guard::default_blocklist_file());
    let Ok(path) = blocklist_path(app) else {
        return defaults();
    };
    match std::fs::read_to_string(&path) {
        Ok(body) => guard::parse_blocklist(&body),
        Err(_) => {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, guard::default_blocklist_file());
            defaults()
        }
    }
}

fn blocked_program(list: &HashSet<String>) -> Option<String> {
    let running = native::running_process_names();
    guard::find_blocked(list, running.iter().map(String::as_str))
}

fn ensure_allowed(app: &AppHandle, list: &HashSet<String>) -> AppResult<()> {
    if app.state::<ClickerState>().running.load(Ordering::SeqCst) {
        return Err(AppError::State(
            "Stop the auto clicker before using macros".into(),
        ));
    }
    if let Some(program) = blocked_program(list) {
        return Err(AppError::State(guard::blocked_message(&program)));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Recording

pub fn start_recording(app: &AppHandle) -> AppResult<MacroStatus> {
    let list = load_blocklist(app);
    ensure_allowed(app, &list)?;
    with_ctrl(|c| -> AppResult<()> {
        if c.recorder.is_some() || c.player.is_some() {
            return Err(AppError::State(
                "A macro is already recording or playing".into(),
            ));
        }
        c.recorder = Some(recorder::start().map_err(AppError::State)?);
        c.run = 0;
        c.message = None;
        Ok(())
    })?;
    log::info!("[Macro] Recording started");
    spawn_watcher(app.clone(), list);
    emit(app);
    Ok(current_status())
}

fn finish_recording(c: &mut Controller, message: Option<String>) -> bool {
    let Some(rec) = c.recorder.take() else {
        return false;
    };
    // Hotkey keys are stripped once hotkeys exist (step 3).
    let (mac, truncated) = rec.stop("Macro", &[]);
    log::info!(
        "[Macro] Recording stopped: {} events, {} ms",
        mac.events.len(),
        mac.duration_us / 1000
    );
    c.message = message
        .or_else(|| truncated.then(|| "Recording was too long and was cut short".to_string()));
    c.current = Some(Arc::new(mac));
    true
}

pub fn stop_recording(app: &AppHandle) -> AppResult<MacroStatus> {
    with_ctrl(|c| finish_recording(c, None));
    emit(app);
    Ok(current_status())
}

// ---------------------------------------------------------------------------
// Playback

pub fn play(app: &AppHandle, opts: PlaybackOptions) -> AppResult<MacroStatus> {
    let list = load_blocklist(app);
    ensure_allowed(app, &list)?;
    with_ctrl(|c| -> AppResult<()> {
        if c.recorder.is_some() || c.player.is_some() {
            return Err(AppError::State(
                "A macro is already recording or playing".into(),
            ));
        }
        let mac = c
            .current
            .clone()
            .ok_or_else(|| AppError::State("Record or load a macro first".into()))?;
        let app_run = app.clone();
        let handle = player::start(mac, opts, move |run| {
            with_ctrl(|c| c.run = run);
            emit(&app_run);
        })
        .map_err(AppError::State)?;
        c.player = Some(handle);
        c.run = 0;
        c.message = None;
        Ok(())
    })?;
    log::info!("[Macro] Playback started");
    spawn_watcher(app.clone(), list);
    emit(app);
    Ok(current_status())
}

pub fn stop_playback(app: &AppHandle, reason: &str) -> AppResult<MacroStatus> {
    let handle = with_ctrl(|c| c.player.take());
    if let Some(h) = handle {
        h.request_stop(reason);
        let outcome = h.wait();
        with_ctrl(|c| c.message = Some(outcome_message(&outcome)));
    }
    emit(app);
    Ok(current_status())
}

fn outcome_message(outcome: &PlayOutcome) -> String {
    match outcome {
        PlayOutcome::Finished { runs } => format!("Played {runs} time(s)"),
        PlayOutcome::Stopped { runs, reason } => format!("{reason} (after {runs} run(s))"),
    }
}

/// Stops whatever is running. Used by the stop hotkey and on exit.
pub fn stop_all(app: &AppHandle, reason: &str) {
    with_ctrl(|c| finish_recording(c, None));
    let _ = stop_playback(app, reason);
}

// ---------------------------------------------------------------------------
// Watcher: anti-cheat checks while active, and cleanup when playback ends.

fn spawn_watcher(app: AppHandle, list: HashSet<String>) {
    let generation = SESSION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new()
        .name("macro-watcher".into())
        .spawn(move || loop {
            std::thread::sleep(WATCH_INTERVAL);
            if SESSION_GEN.load(Ordering::SeqCst) != generation {
                return;
            }
            let (recording, playing, finished) = with_ctrl(|c| {
                (
                    c.recorder.is_some(),
                    c.player.is_some(),
                    c.player.as_ref().is_some_and(|p| p.is_finished()),
                )
            });
            if !recording && !playing {
                return;
            }
            if finished {
                let handle = with_ctrl(|c| c.player.take());
                if let Some(h) = handle {
                    let outcome = h.wait();
                    with_ctrl(|c| c.message = Some(outcome_message(&outcome)));
                    emit(&app);
                }
                return;
            }
            if let Some(program) = blocked_program(&list) {
                let msg = guard::blocked_message(&program);
                log::warn!("[Macro] {msg}");
                if recording {
                    with_ctrl(|c| finish_recording(c, Some(msg)));
                    emit(&app);
                } else {
                    let _ = stop_playback(&app, &msg);
                }
                return;
            }
            if recording {
                emit(&app);
            }
        });
}

// ---------------------------------------------------------------------------
// Files

pub fn save_to_file(path: &str) -> AppResult<()> {
    let mac = with_ctrl(|c| c.current.clone())
        .ok_or_else(|| AppError::State("There is no macro to save".into()))?;
    let body = mac.to_json().map_err(AppError::InvalidSetting)?;
    std::fs::write(path, body)?;
    Ok(())
}

pub fn load_from_file(app: &AppHandle, path: &str) -> AppResult<MacroStatus> {
    let body = std::fs::read_to_string(path)?;
    let mut mac = Macro::from_json(&body).map_err(AppError::InvalidSetting)?;
    if mac.name.is_empty() {
        if let Some(stem) = std::path::Path::new(path).file_stem() {
            mac.name = stem.to_string_lossy().into_owned();
        }
    }
    with_ctrl(|c| -> AppResult<()> {
        if c.recorder.is_some() || c.player.is_some() {
            return Err(AppError::State(
                "Stop the macro before loading another".into(),
            ));
        }
        c.current = Some(Arc::new(mac));
        c.message = None;
        c.run = 0;
        Ok(())
    })?;
    emit(app);
    Ok(current_status())
}

// ---------------------------------------------------------------------------
// Tauri commands

#[tauri::command]
pub fn macro_get_status() -> MacroStatus {
    current_status()
}

#[tauri::command]
pub fn macro_start_recording(app: AppHandle) -> AppResult<MacroStatus> {
    start_recording(&app)
}

#[tauri::command]
pub fn macro_stop_recording(app: AppHandle) -> AppResult<MacroStatus> {
    stop_recording(&app)
}

#[tauri::command]
pub fn macro_play(app: AppHandle, options: PlaybackOptions) -> AppResult<MacroStatus> {
    play(&app, options)
}

// Async: waits for the player thread to release held keys.
#[tauri::command(async)]
pub fn macro_stop(app: AppHandle) -> AppResult<MacroStatus> {
    stop_all(&app, "Stopped");
    Ok(current_status())
}

#[tauri::command]
pub fn macro_save_file(path: String) -> AppResult<()> {
    save_to_file(&path)
}

#[tauri::command]
pub fn macro_load_file(app: AppHandle, path: String) -> AppResult<MacroStatus> {
    load_from_file(&app, &path)
}

/// Creates the blocklist file if needed and opens it in the default editor.
#[tauri::command]
pub fn macro_open_blocklist(app: AppHandle) -> AppResult<String> {
    load_blocklist(&app);
    let path = blocklist_path(&app)?;
    open::that_detached(&path)?;
    Ok(path.to_string_lossy().into_owned())
}
