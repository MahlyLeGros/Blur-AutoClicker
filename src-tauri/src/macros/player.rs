//! Replays a macro on its own thread with the recorded timing.

use super::model::Macro;
use super::model::MacroEventKind;
use super::native::{
    current_cursor_position, mouse_captured, send_event, virtual_desk, VirtualDesk,
};
use super::playback::{
    plan_event, plan_run_start, returns_to_start_in_games, scaled_offset, undo_steps, HeldInputs,
    Playable, PlaybackOptions,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a "is a game holding the mouse" answer is reused.
const CAPTURE_PROBE_INTERVAL: Duration = Duration::from_millis(50);
/// Below this the player spins instead of sleeping, for accurate timing.
const SPIN_THRESHOLD: Duration = Duration::from_millis(2);
/// Largest raw step when turning a game camera back, and the pause between
/// steps, so games do not drop one huge jump.
const UNDO_STEP_COUNTS: i32 = 40;
const UNDO_STEP_PAUSE: Duration = Duration::from_millis(1);
/// Longest single sleep, so a stop request is seen quickly.
const MAX_SLEEP: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq)]
pub enum PlayOutcome {
    Finished { runs: u32 },
    Stopped { runs: u32, reason: String },
}

pub struct PlayerHandle {
    stop: Arc<AtomicBool>,
    reason: Arc<std::sync::Mutex<Option<String>>>,
    join: Option<JoinHandle<PlayOutcome>>,
}

impl PlayerHandle {
    pub fn request_stop(&self, reason: &str) {
        if let Ok(mut r) = self.reason.lock() {
            r.get_or_insert_with(|| reason.to_string());
        }
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn is_finished(&self) -> bool {
        self.join.as_ref().is_none_or(|j| j.is_finished())
    }

    pub fn wait(mut self) -> PlayOutcome {
        self.join
            .take()
            .and_then(|j| j.join().ok())
            .unwrap_or(PlayOutcome::Stopped {
                runs: 0,
                reason: "Playback thread crashed".into(),
            })
    }
}

/// `on_run` is called with the 1-based number of each run as it starts.
pub fn start(
    mac: Arc<Macro>,
    opts: PlaybackOptions,
    on_run: impl Fn(u32) + Send + 'static,
) -> Result<PlayerHandle, String> {
    if mac.is_empty() {
        return Err("The macro is empty".into());
    }
    let opts = opts.sanitized();
    let stop = Arc::new(AtomicBool::new(false));
    let reason = Arc::new(std::sync::Mutex::new(None::<String>));
    let stop_t = stop.clone();
    let reason_t = reason.clone();
    let join = std::thread::Builder::new()
        .name("macro-player".into())
        .spawn(move || {
            let mut held = HeldInputs::default();
            let mut runs = 0u32;
            while opts.has_more_after(runs) && !stop_t.load(Ordering::SeqCst) {
                if runs > 0 && opts.repeat_gap_ms > 0 {
                    wait_until(
                        Instant::now() + Duration::from_millis(opts.repeat_gap_ms),
                        &stop_t,
                    );
                    if stop_t.load(Ordering::SeqCst) {
                        break;
                    }
                }
                runs += 1;
                on_run(runs);
                play_once(&mac, &opts, &stop_t, &mut held);
            }
            // Never leave a key or button stuck down.
            let desk = virtual_desk();
            for kind in held.drain_release_events() {
                send_event(&kind, desk);
            }
            if stop_t.load(Ordering::SeqCst) {
                let reason = reason_t
                    .lock()
                    .ok()
                    .and_then(|r| r.clone())
                    .unwrap_or_else(|| "Stopped".into());
                PlayOutcome::Stopped { runs, reason }
            } else {
                PlayOutcome::Finished { runs }
            }
        })
        .map_err(|e| format!("playback thread could not start: {e}"))?;
    Ok(PlayerHandle {
        stop,
        reason,
        join: Some(join),
    })
}

fn play_once(mac: &Macro, opts: &PlaybackOptions, stop: &AtomicBool, held: &mut HeldInputs) {
    let start = Instant::now();
    let desk: Option<VirtualDesk> = virtual_desk();
    let mut captured = mouse_captured(desk);
    let mut probed_at = Instant::now();

    // Absolute: go back to where the recording started. Relative: keep the
    // cursor where the last run left it and shift the path from there.
    let (move_to, offset) =
        plan_run_start(opts, captured, mac.path_origin(), current_cursor_position());
    if let Some((x, y)) = move_to {
        send_event(&MacroEventKind::MoveAbs { x, y }, desk);
    }

    // Raw movement sent this run, to undo it in Absolute mode.
    let mut raw_net: (i64, i64) = (0, 0);

    for ev in &mac.events {
        let due = start + scaled_offset(ev.t, opts.speed);
        if !wait_until(due, stop) {
            return;
        }
        if probed_at.elapsed() >= CAPTURE_PROBE_INTERVAL {
            captured = mouse_captured(desk);
            probed_at = Instant::now();
        }
        match plan_event(&ev.kind, opts, captured, offset) {
            Playable::AsIs => {
                if send_event(&ev.kind, desk) {
                    held.note(ev);
                    if let MacroEventKind::MoveRel { dx, dy } = ev.kind {
                        raw_net.0 += i64::from(dx);
                        raw_net.1 += i64::from(dy);
                    }
                }
            }
            Playable::MoveTo { x, y } => {
                send_event(&MacroEventKind::MoveAbs { x, y }, desk);
            }
            Playable::Skip => {}
        }
    }
    // Keep the recorded tail (time between the last event and the stop).
    let end = start + scaled_offset(mac.duration_us, opts.speed);
    if !wait_until(end, stop) {
        return;
    }
    // Absolute in 3D games: turn the camera back to where the recording started.
    if returns_to_start_in_games(opts) {
        for (dx, dy) in undo_steps(raw_net, UNDO_STEP_COUNTS) {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            send_event(&MacroEventKind::MoveRel { dx, dy }, desk);
            std::thread::sleep(UNDO_STEP_PAUSE);
        }
    }
}

/// Waits until `due`. Returns false if a stop was requested.
fn wait_until(due: Instant, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let now = Instant::now();
        if now >= due {
            return true;
        }
        let left = due - now;
        if left > SPIN_THRESHOLD {
            std::thread::sleep((left - SPIN_THRESHOLD).min(MAX_SLEEP));
        } else {
            std::thread::yield_now();
        }
    }
}
