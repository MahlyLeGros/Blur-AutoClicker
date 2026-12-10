//! TinyTask-style macros: record mouse and keyboard input, then replay it.
//!
//! - `model`: file format and recording buffer (pure, tested)
//! - `playback`: playback options and rules (pure, tested)
//! - `guard`: anti-cheat blocklist (pure, tested)
//! - `settings`: hotkeys and playback preferences (pure, tested)
//! - `edit`: editor steps, with movement grouped (pure, tested)
//! - `library`: saved recordings listed in the Macro tab (pure parts, tested)
//! - `recorder` / `player` / `native`: the Windows side
//! - this file: the controller the Tauri commands talk to

pub mod edit;
pub mod guard;
pub mod library;
pub mod model;
mod native;
pub mod playback;
mod player;
mod recorder;
pub mod settings;

use crate::error::{poisoned_inner, AppError, AppResult};
use crate::hotkeys::{is_binding_pressed_for_feature, parse_hotkey_binding, HotkeyBinding};
use crate::ClickerState;
use library::LibraryEntry;
use model::Macro;
use playback::PlaybackOptions;
use player::{PlayOutcome, PlayerHandle};
use recorder::RecorderHandle;
use serde::Serialize;
use settings::MacroSettings;
use std::collections::{HashMap, HashSet};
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
    /// Library id of the loaded macro, if it is in the library.
    pub current_id: Option<String>,
    /// Bumped whenever the library changes, so the tab knows to reload it.
    pub library_rev: u64,
}

#[derive(Default)]
struct Controller {
    recorder: Option<RecorderHandle>,
    player: Option<PlayerHandle>,
    current: Option<Arc<Macro>>,
    current_id: Option<String>,
    /// A finished recording not yet written to the library.
    unsaved_recording: bool,
    library_rev: u64,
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
        current_id: c.current_id.clone(),
        library_rev: c.library_rev,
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
    c.unsaved_recording = !mac.is_empty();
    c.current = Some(Arc::new(mac));
    c.current_id = None;
    true
}

/// Writes a just-finished recording to the library under the next
/// "Macro N" name. Called after `finish_recording`, outside the lock.
fn save_new_recording(app: &AppHandle) {
    let pending = with_ctrl(|c| {
        if !std::mem::take(&mut c.unsaved_recording) {
            return None;
        }
        c.current.clone()
    });
    let Some(mac) = pending else {
        return;
    };
    match add_to_library(app, &mac, None) {
        Ok(entry) => with_ctrl(|c| {
            // Only claim the id if nothing else was loaded meanwhile.
            if c.current.as_ref().is_some_and(|m| Arc::ptr_eq(m, &mac)) {
                c.current = Some(Arc::new(Macro {
                    name: entry.name.clone(),
                    ..(*mac).clone()
                }));
                c.current_id = Some(entry.id);
            }
            c.library_rev += 1;
        }),
        Err(e) => {
            log::warn!("[Macro] Could not save the recording to the library: {e}");
            with_ctrl(|c| c.message = Some(format!("Recording not saved: {e}")));
        }
    }
}

pub fn stop_recording(app: &AppHandle) -> AppResult<MacroStatus> {
    let vks = record_hotkey_vks(app);
    with_ctrl(|c| finish_recording(c, None, &vks));
    save_new_recording(app);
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
    save_new_recording(app);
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
                    save_new_recording(&app);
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
            type InjectedKey = (Option<*const Macro>, Vec<String>);
            let mut injected_cache: Option<(InjectedKey, bool)> = None;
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

                // While a macro plays, a key it replays only counts from
                // physical input (the hooks). Keys it never replays can be
                // read from the key state too, so the play key still stops
                // playback if the hooks miss it (Windows drops hooks that
                // answer too slowly under heavy injected input).
                let playing = current_status().state == MacroState::Playing;
                let mut allow_polled = |b: &HotkeyBinding| {
                    if !playing {
                        return true;
                    }
                    let mac = with_ctrl(|c| c.current.clone());
                    let key = (mac.as_ref().map(Arc::as_ptr), b.key_tokens.clone());
                    if injected_cache.as_ref().map(|(k, _)| k) != Some(&key) {
                        let injects = mac.as_ref().is_some_and(|m| m.presses_any(&hotkey_vks(b)));
                        injected_cache = Some((key, injects));
                    }
                    !injected_cache.as_ref().is_some_and(|(_, injects)| *injects)
                };
                let mut pressed = |b: &Option<HotkeyBinding>| {
                    b.as_ref().is_some_and(|b| {
                        let polled = allow_polled(b);
                        is_binding_pressed_for_feature(b, strict, polled)
                    })
                };
                let record_now = !capture && !playing && pressed(record_b);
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
    ensure_idle()?;
    // Opening a file also adds it to the library, so it shows in the list.
    let entry = add_to_library(app, &mac, Some(&mac.name))?;
    with_ctrl(|c| {
        mac.name = entry.name.clone();
        c.current = Some(Arc::new(mac));
        c.current_id = Some(entry.id);
        c.library_rev += 1;
        c.message = None;
        c.run = 0;
    });
    emit(app);
    Ok(current_status())
}

fn ensure_idle() -> AppResult<()> {
    with_ctrl(|c| {
        if c.recorder.is_some() || c.player.is_some() {
            Err(AppError::State("Stop the macro first".into()))
        } else {
            Ok(())
        }
    })
}

// ---------------------------------------------------------------------------
// Library: one .blurmacro file per macro in <data>/macros, named by id.

fn library_dir(app: &AppHandle) -> AppResult<PathBuf> {
    data_file(app, library::LIBRARY_DIR)
}

fn library_path(app: &AppHandle, id: &str) -> AppResult<PathBuf> {
    if !library::is_valid_id(id) {
        return Err(AppError::InvalidSetting("Unknown macro".into()));
    }
    Ok(library_dir(app)?.join(format!("{id}.{}", library::FILE_EXT)))
}

fn epoch_ms(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

type LibraryCache = HashMap<String, (std::time::SystemTime, LibraryEntry)>;

/// Parsed entries keyed by id, reused while the file's mtime is unchanged
/// (macro files can be large).
static LIBRARY_CACHE: Mutex<Option<LibraryCache>> = Mutex::new(None);

fn entry_for(id: &str, mac: &Macro, modified: std::time::SystemTime) -> LibraryEntry {
    LibraryEntry {
        id: id.to_string(),
        name: mac.name.clone(),
        event_count: mac.events.len(),
        duration_ms: mac.duration_us / 1000,
        modified_ms: epoch_ms(modified),
    }
}

pub fn list_library(app: &AppHandle) -> AppResult<Vec<LibraryEntry>> {
    let dir = library_dir(app)?;
    let Ok(read) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut cache = LIBRARY_CACHE.lock().unwrap_or_else(poisoned_inner);
    let cache = cache.get_or_insert_with(HashMap::new);
    let mut entries = Vec::new();
    for item in read.flatten() {
        let path = item.path();
        if path.extension().and_then(|e| e.to_str()) != Some(library::FILE_EXT) {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !library::is_valid_id(id) {
            continue;
        }
        let Ok(modified) = item.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if let Some((seen, entry)) = cache.get(id) {
            if *seen == modified {
                entries.push(entry.clone());
                continue;
            }
        }
        let Ok(body) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(mac) = Macro::from_json(&body) else {
            log::warn!(
                "[Macro] Skipping unreadable library file {}",
                path.display()
            );
            continue;
        };
        let entry = entry_for(id, &mac, modified);
        cache.insert(id.to_string(), (modified, entry.clone()));
        entries.push(entry);
    }
    library::sort_entries(&mut entries);
    Ok(entries)
}

/// Writes `mac` as a new library file. `name` is kept if given (and not
/// empty), otherwise the next "Macro N" is used.
fn add_to_library(app: &AppHandle, mac: &Macro, name: Option<&str>) -> AppResult<LibraryEntry> {
    let existing = list_library(app)?;
    let name = name
        .and_then(library::clean_name)
        .unwrap_or_else(|| library::next_default_name(existing.iter().map(|e| e.name.as_str())));
    let id = library::new_id(
        epoch_ms(std::time::SystemTime::now()),
        existing.iter().map(|e| e.id.as_str()),
    );
    let dir = library_dir(app)?;
    std::fs::create_dir_all(&dir)?;
    let mac = Macro {
        name,
        ..mac.clone()
    };
    let path = library_path(app, &id)?;
    std::fs::write(&path, mac.to_json().map_err(AppError::InvalidSetting)?)?;
    let modified = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .unwrap_or_else(|_| std::time::SystemTime::now());
    Ok(entry_for(&id, &mac, modified))
}

fn read_library_macro(app: &AppHandle, id: &str) -> AppResult<Macro> {
    let body = std::fs::read_to_string(library_path(app, id)?)?;
    Macro::from_json(&body).map_err(AppError::InvalidSetting)
}

pub fn select_from_library(app: &AppHandle, id: &str) -> AppResult<MacroStatus> {
    ensure_idle()?;
    let mac = read_library_macro(app, id)?;
    with_ctrl(|c| {
        c.current = Some(Arc::new(mac));
        c.current_id = Some(id.to_string());
        c.message = None;
        c.run = 0;
    });
    emit(app);
    Ok(current_status())
}

pub fn rename_in_library(app: &AppHandle, id: &str, name: &str) -> AppResult<MacroStatus> {
    let name = library::clean_name(name)
        .ok_or_else(|| AppError::InvalidSetting("The name cannot be empty".into()))?;
    let mut mac = read_library_macro(app, id)?;
    mac.name = name;
    std::fs::write(
        library_path(app, id)?,
        mac.to_json().map_err(AppError::InvalidSetting)?,
    )?;
    with_ctrl(|c| {
        if c.current_id.as_deref() == Some(id) {
            if let Some(cur) = c.current.as_ref() {
                c.current = Some(Arc::new(Macro {
                    name: mac.name.clone(),
                    ..(**cur).clone()
                }));
            }
        }
        c.library_rev += 1;
    });
    emit(app);
    Ok(current_status())
}

pub fn open_in_editor(app: &AppHandle, id: &str) -> AppResult<edit::MacroDraft> {
    Ok(edit::to_draft(&read_library_macro(app, id)?))
}

pub fn save_from_editor(
    app: &AppHandle,
    id: &str,
    draft: &edit::MacroDraft,
) -> AppResult<MacroStatus> {
    let source = read_library_macro(app, id)?;
    let mut mac =
        edit::from_draft(&source, draft, native::scan_for_vk).map_err(AppError::InvalidSetting)?;
    mac.name = source.name.clone();
    if mac.is_empty() {
        return Err(AppError::InvalidSetting(
            "A macro needs at least one action".into(),
        ));
    }
    std::fs::write(
        library_path(app, id)?,
        mac.to_json().map_err(AppError::InvalidSetting)?,
    )?;
    with_ctrl(|c| {
        // A playing macro keeps its own copy and finishes unchanged.
        if c.current_id.as_deref() == Some(id) {
            c.current = Some(Arc::new(mac));
        }
        c.library_rev += 1;
    });
    emit(app);
    Ok(current_status())
}

pub fn delete_from_library(app: &AppHandle, id: &str) -> AppResult<MacroStatus> {
    let path = library_path(app, id)?;
    with_ctrl(|c| -> AppResult<()> {
        if c.current_id.as_deref() == Some(id) && c.player.is_some() {
            return Err(AppError::State("Stop the macro before deleting it".into()));
        }
        Ok(())
    })?;
    std::fs::remove_file(&path)?;
    with_ctrl(|c| {
        // The macro stays loaded and playable; it is just no longer saved.
        if c.current_id.as_deref() == Some(id) {
            c.current_id = None;
        }
        c.library_rev += 1;
    });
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
pub fn macro_list_library(app: AppHandle) -> AppResult<Vec<LibraryEntry>> {
    list_library(&app)
}

#[tauri::command]
pub fn macro_select(app: AppHandle, id: String) -> AppResult<MacroStatus> {
    select_from_library(&app, &id)
}

#[tauri::command]
pub fn macro_rename(app: AppHandle, id: String, name: String) -> AppResult<MacroStatus> {
    rename_in_library(&app, &id, &name)
}

#[tauri::command]
pub fn macro_edit_open(app: AppHandle, id: String) -> AppResult<edit::MacroDraft> {
    open_in_editor(&app, &id)
}

#[tauri::command]
pub fn macro_edit_save(
    app: AppHandle,
    id: String,
    draft: edit::MacroDraft,
) -> AppResult<MacroStatus> {
    save_from_editor(&app, &id, &draft)
}

#[tauri::command]
pub fn macro_delete(app: AppHandle, id: String) -> AppResult<MacroStatus> {
    delete_from_library(&app, &id)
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
