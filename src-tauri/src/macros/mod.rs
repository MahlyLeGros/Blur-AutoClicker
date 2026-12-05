//! TinyTask-style macros: record mouse and keyboard input, then replay it.
//!
//! - `model`: file format and recording buffer (pure, tested)
//! - `playback`: playback options and rules (pure, tested)
//! - `guard`: anti-cheat blocklist (pure, tested)
//! - `settings`: hotkeys and playback preferences (pure, tested)
//! - `recorder` / `player` / `native`: the Windows side
//! - this file: the controller the Tauri commands talk to

pub mod guard;
pub mod model;
mod native;
pub mod playback;
mod player;
mod recorder;
pub mod settings;

use crate::error::{poisoned_inner, AppError, AppResult};
use crate::hotkeys::{is_binding_pressed_for_feature, parse_hotkey_binding, HotkeyBinding};
use crate::ClickerState;
use model::Macro;
use playback::PlaybackOptions;
use player::{PlayOutcome, PlayerHandle};
use recorder::RecorderHandle;
use serde::Serialize;
use settings::MacroSettings;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub const STATUS_EVENT: &str = "macro-status";
const WATCH_INTERVAL: Duration = Duration::from_millis(500);
const HOTKEY_POLL_INTERVAL: Duration = Duration::from_millis(15);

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

/// True while a macro records or plays. The tray icon and the on-screen
/// indicator show it the same way as a running clicker.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

/// What the on-screen indicator should show: a red REC dot while recording,
/// the usual cursor otherwise.
pub fn indicator_mode() -> &'static str {
    if !is_active() {
        return "clicker";
    }
    match current_status().state {
        MacroState::Recording => "macroRecord",
        MacroState::Playing => "macroPlay",
        MacroState::Idle => "clicker",
    }
}

fn emit(app: &AppHandle) {
    let status = current_status();
    let active = status.state != MacroState::Idle;
    if ACTIVE.swap(active, Ordering::SeqCst) != active {
        crate::icon::set_app_icons(app);
    }
    let _ = app.emit(STATUS_EVENT, status);
}

// ---------------------------------------------------------------------------
// Anti-cheat blocklist

/// Same folder as settings.json (portable data folder in portable mode).
fn data_file(app: &AppHandle, name: &str) -> AppResult<PathBuf> {
    if crate::portable::is_portable() {
        if let Some(dir) = crate::portable::data_dir() {
            return Ok(dir.join(name));
        }
    }
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(name))
        .map_err(|err| AppError::State(format!("app data directory unavailable: {err}")))
}

pub fn blocklist_path(app: &AppHandle) -> AppResult<PathBuf> {
    data_file(app, guard::BLOCKLIST_FILE_NAME)
}

// ---------------------------------------------------------------------------
// Settings

static SETTINGS: Mutex<Option<MacroSettings>> = Mutex::new(None);

pub fn current_settings(app: &AppHandle) -> MacroSettings {
    let mut guard = SETTINGS.lock().unwrap_or_else(poisoned_inner);
    guard
        .get_or_insert_with(|| {
            data_file(app, settings::SETTINGS_FILE_NAME)
                .ok()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|body| MacroSettings::from_json_or_default(&body))
                .unwrap_or_default()
        })
        .clone()
}

pub fn update_settings(app: &AppHandle, next: MacroSettings) -> AppResult<MacroSettings> {
    let next = next.sanitized();
    let record = parse_hotkey_binding(&next.record_hotkey)?;
    let play = parse_hotkey_binding(&next.play_hotkey)?;
    if record == play {
        return Err(AppError::HotkeyConflict(
            "Record and play need different hotkeys".into(),
        ));
    }
    let path = data_file(app, settings::SETTINGS_FILE_NAME)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_string_pretty(&next).map_err(|e| {
        AppError::InvalidSetting(format!("macro settings could not be written: {e}"))
    })?;
    std::fs::write(&path, body)?;
    *SETTINGS.lock().unwrap_or_else(poisoned_inner) = Some(next.clone());
    Ok(next)
}

/// Virtual keys to trim from the ends of a recording: the record hotkey's
/// main keys plus any modifiers it uses (both sides).
fn hotkey_vks(binding: &HotkeyBinding) -> Vec<u16> {
    const CTRL: [u16; 3] = [0x11, 0xA2, 0xA3];
    const SHIFT: [u16; 3] = [0x10, 0xA0, 0xA1];
    const ALT: [u16; 3] = [0x12, 0xA4, 0xA5];
    const WIN: [u16; 2] = [0x5B, 0x5C];
    let mut vks: Vec<u16> = binding
        .main_vks
        .iter()
        .filter_map(|v| u16::try_from(*v).ok())
        .collect();
    if binding.ctrl || binding.left_ctrl || binding.right_ctrl {
        vks.extend(CTRL);
    }
    if binding.shift || binding.left_shift || binding.right_shift {
        vks.extend(SHIFT);
    }
    if binding.alt || binding.left_alt || binding.right_alt {
        vks.extend(ALT);
    }
    if binding.super_key || binding.left_super || binding.right_super {
        vks.extend(WIN);
    }
    vks
}

fn record_hotkey_vks(app: &AppHandle) -> Vec<u16> {
    parse_hotkey_binding(&current_settings(app).record_hotkey)
        .map(|b| hotkey_vks(&b))
        .unwrap_or_default()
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

fn finish_recording(c: &mut Controller, message: Option<String>, strip_vks: &[u16]) -> bool {
    let Some(rec) = c.recorder.take() else {
        return false;
    };
    let (mac, truncated) = rec.stop("Macro", strip_vks);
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
    let vks = record_hotkey_vks(app);
    with_ctrl(|c| finish_recording(c, None, &vks));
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
    let vks = record_hotkey_vks(app);
    with_ctrl(|c| finish_recording(c, None, &vks));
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
                    let vks = record_hotkey_vks(&app);
                    with_ctrl(|c| finish_recording(c, Some(msg), &vks));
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
// Hotkeys: record toggles recording, play toggles playback.

fn set_message(app: &AppHandle, message: String) {
    with_ctrl(|c| c.message = Some(message));
    emit(app);
}

fn on_record_hotkey(app: &AppHandle) {
    let state = current_status().state;
    let result = match state {
        MacroState::Idle => start_recording(app).map(|_| ()),
        MacroState::Recording => stop_recording(app).map(|_| ()),
        MacroState::Playing => Ok(()),
    };
    if let Err(e) = result {
        set_message(app, e.to_string());
    }
}

fn on_play_hotkey(app: &AppHandle) {
    let state = current_status().state;
    let result = match state {
        MacroState::Idle => play(app, current_settings(app).playback).map(|_| ()),
        MacroState::Playing => stop_playback(app, "Stopped from hotkey").map(|_| ()),
        // Like TinyTask: the play key also ends a recording.
        MacroState::Recording => stop_recording(app).map(|_| ()),
    };
    if let Err(e) = result {
        set_message(app, e.to_string());
    }
}

/// Polls the macro hotkeys. Runs for the app's lifetime.
pub fn start_hotkey_poller(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("macro-hotkeys".into())
        .spawn(move || {
            let mut cached: Option<(String, String, Option<HotkeyBinding>, Option<HotkeyBinding>)> =
                None;
            let mut record_was = false;
            let mut play_was = false;
            loop {
                std::thread::sleep(HOTKEY_POLL_INTERVAL);
                let clicker = app.state::<ClickerState>();
                let capture = clicker.hotkey_capture_active.load(Ordering::SeqCst);
                let strict = clicker
                    .settings
                    .lock()
                    .unwrap_or_else(poisoned_inner)
                    .strict_hotkey_modifiers;

                let s = current_settings(&app);
                let stale = cached
                    .as_ref()
                    .is_none_or(|(r, p, _, _)| *r != s.record_hotkey || *p != s.play_hotkey);
                if stale {
                    cached = Some((
                        s.record_hotkey.clone(),
                        s.play_hotkey.clone(),
                        parse_hotkey_binding(&s.record_hotkey).ok(),
                        parse_hotkey_binding(&s.play_hotkey).ok(),
                    ));
                }
                let Some((_, _, record_b, play_b)) = cached.as_ref() else {
                    continue;
                };

                // While a macro plays, only physical key presses count.
                let allow_polled = current_status().state != MacroState::Playing;
                let pressed = |b: &Option<HotkeyBinding>| {
                    b.as_ref()
                        .is_some_and(|b| is_binding_pressed_for_feature(b, strict, allow_polled))
                };
                let record_now = !capture && pressed(record_b);
                let play_now = !capture && pressed(play_b);

                if record_now && !record_was {
                    on_record_hotkey(&app);
                }
                if play_now && !play_was {
                    on_play_hotkey(&app);
                }
                record_was = record_now;
                play_was = play_now;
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

#[tauri::command]
pub fn macro_get_settings(app: AppHandle) -> MacroSettings {
    current_settings(&app)
}

#[tauri::command]
pub fn macro_set_settings(app: AppHandle, settings: MacroSettings) -> AppResult<MacroSettings> {
    update_settings(&app, settings)
}

/// Creates the blocklist file if needed and opens it in the default editor.
#[tauri::command]
pub fn macro_open_blocklist(app: AppHandle) -> AppResult<String> {
    load_blocklist(&app);
    let path = blocklist_path(&app)?;
    open::that_detached(&path)?;
    Ok(path.to_string_lossy().into_owned())
}
