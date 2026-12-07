//! Playback rules that do not touch Windows: options, timing and which kind
//! of mouse movement to replay.

use super::model::{MacroEvent, MacroEventKind, MouseButton};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 20.0;
pub const MAX_REPEAT_GAP_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum MoveMode {
    /// Replay cursor positions on the desktop, raw movement when a game has
    /// captured the mouse (cursor hidden or clipped).
    #[default]
    Auto,
    /// Always replay cursor positions (like TinyTask).
    Absolute,
    /// Always replay raw movement.
    Relative,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackOptions {
    /// 1.0 = recorded speed, 2.0 = twice as fast.
    pub speed: f64,
    /// 0 = loop until stopped.
    pub repeat: u32,
    /// Pause between two repetitions.
    pub repeat_gap_ms: u64,
    #[serde(default)]
    pub move_mode: MoveMode,
}

impl Default for PlaybackOptions {
    fn default() -> Self {
        Self {
            speed: 1.0,
            repeat: 1,
            repeat_gap_ms: 0,
            move_mode: MoveMode::Auto,
        }
    }
}

impl PlaybackOptions {
    /// The payload comes from the webview and is not trusted.
    pub fn sanitized(self) -> Self {
        let speed = if self.speed.is_finite() {
            self.speed.clamp(MIN_SPEED, MAX_SPEED)
        } else {
            1.0
        };
        Self {
            speed,
            repeat: self.repeat,
            repeat_gap_ms: self.repeat_gap_ms.min(MAX_REPEAT_GAP_MS),
            move_mode: self.move_mode,
        }
    }

    pub fn loops_forever(&self) -> bool {
        self.repeat == 0
    }

    pub fn has_more_after(&self, finished_runs: u32) -> bool {
        self.loops_forever() || finished_runs < self.repeat
    }
}

/// Time from the start of a run at which an event recorded at `t_us` plays.
pub fn scaled_offset(t_us: u64, speed: f64) -> Duration {
    let speed = if speed.is_finite() && speed > 0.0 {
        speed
    } else {
        1.0
    };
    Duration::from_secs_f64(t_us as f64 / 1_000_000.0 / speed)
}

/// What to send for one recorded event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playable {
    /// Send the event as recorded.
    AsIs,
    /// Move the cursor to this virtual-screen position instead.
    MoveTo { x: i32, y: i32 },
    /// Do not send it.
    Skip,
}

/// Decides how a recorded event plays.
///
/// - Absolute: cursor positions exactly as recorded.
/// - Relative: the same path, shifted by `offset` so it starts from where the
///   cursor was when the run began; raw movement while a game holds the mouse.
/// - Auto: exact positions on the desktop, raw movement in games.
///
/// Non-movement events always play.
pub fn plan_event(
    kind: &MacroEventKind,
    mode: MoveMode,
    mouse_captured: bool,
    offset: (i32, i32),
) -> Playable {
    match *kind {
        MacroEventKind::MoveAbs { x, y } => match mode {
            MoveMode::Absolute => Playable::AsIs,
            MoveMode::Auto if !mouse_captured => Playable::AsIs,
            MoveMode::Relative if !mouse_captured => Playable::MoveTo {
                x: x.saturating_add(offset.0),
                y: y.saturating_add(offset.1),
            },
            _ => Playable::Skip,
        },
        MacroEventKind::MoveRel { .. } => match mode {
            MoveMode::Absolute => Playable::Skip,
            _ if mouse_captured => Playable::AsIs,
            _ => Playable::Skip,
        },
        _ => Playable::AsIs,
    }
}

/// What to do as a run starts, given where the recorded path starts and where
/// the cursor is now. Returns where to move the cursor first (absolute modes go
/// back to the recording's start point) and the offset for relative playback.
pub fn plan_run_start(
    mode: MoveMode,
    mouse_captured: bool,
    origin: Option<(i32, i32)>,
    cursor: Option<(i32, i32)>,
) -> (Option<(i32, i32)>, (i32, i32)) {
    match mode {
        MoveMode::Absolute => (origin, (0, 0)),
        MoveMode::Auto if !mouse_captured => (origin, (0, 0)),
        MoveMode::Auto => (None, (0, 0)),
        MoveMode::Relative => match (origin, cursor) {
            (Some((ox, oy)), Some((cx, cy))) => (None, (cx - ox, cy - oy)),
            _ => (None, (0, 0)),
        },
    }
}

/// Maps a virtual-screen pixel to the 0..=65535 range SendInput expects with
/// MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK.
pub fn normalize_to_virtual_desk(px: i32, origin: i32, size: i32) -> i32 {
    if size <= 1 {
        return 0;
    }
    let rel = (px - origin).clamp(0, size - 1) as f64;
    ((rel * 65535.0) / (size - 1) as f64).round() as i32
}

/// Keys and buttons still held at a given point, so a stopped macro can
/// release them instead of leaving a key stuck down.
#[derive(Debug, Default)]
pub struct HeldInputs {
    keys: Vec<(u16, u16, bool)>,
    buttons: Vec<MouseButton>,
}

impl HeldInputs {
    pub fn note(&mut self, ev: &MacroEvent) {
        match ev.kind {
            MacroEventKind::Key {
                vk,
                scan,
                extended,
                down,
            } => {
                self.keys.retain(|(k, _, _)| *k != vk);
                if down {
                    self.keys.push((vk, scan, extended));
                }
            }
            MacroEventKind::Button { b, down } => {
                self.buttons.retain(|x| *x != b);
                if down {
                    self.buttons.push(b);
                }
            }
            _ => {}
        }
    }

    /// Releases in reverse press order. Clears the list.
    pub fn drain_release_events(&mut self) -> Vec<MacroEventKind> {
        let mut out = Vec::new();
        for (vk, scan, extended) in self.keys.drain(..).rev() {
            out.push(MacroEventKind::Key {
                vk,
                scan,
                extended,
                down: false,
            });
        }
        for b in self.buttons.drain(..).rev() {
            out.push(MacroEventKind::Button { b, down: false });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_scales_offsets() {
        assert_eq!(scaled_offset(2_000_000, 2.0), Duration::from_secs(1));
        assert_eq!(scaled_offset(1_000_000, 0.5), Duration::from_secs(2));
        assert_eq!(scaled_offset(1_000_000, f64::NAN), Duration::from_secs(1));
    }

    #[test]
    fn sanitize_clamps_untrusted_values() {
        let o = PlaybackOptions {
            speed: 1_000.0,
            repeat: 3,
            repeat_gap_ms: u64::MAX,
            move_mode: MoveMode::Auto,
        }
        .sanitized();
        assert_eq!(o.speed, MAX_SPEED);
        assert_eq!(o.repeat_gap_ms, MAX_REPEAT_GAP_MS);
        let nan = PlaybackOptions {
            speed: f64::NAN,
            ..Default::default()
        };
        assert_eq!(nan.sanitized().speed, 1.0);
    }

    #[test]
    fn repeat_counting() {
        let once = PlaybackOptions::default();
        assert!(once.has_more_after(0));
        assert!(!once.has_more_after(1));
        let forever = PlaybackOptions {
            repeat: 0,
            ..Default::default()
        };
        assert!(forever.has_more_after(1_000));
    }

    #[test]
    fn event_planning_per_mode() {
        use Playable::*;
        let abs = MacroEventKind::MoveAbs { x: 10, y: 20 };
        let rel = MacroEventKind::MoveRel { dx: 1, dy: 0 };
        let off = (100, -5);
        // Auto: positions on the desktop, raw movement in games.
        assert_eq!(plan_event(&abs, MoveMode::Auto, false, off), AsIs);
        assert_eq!(plan_event(&rel, MoveMode::Auto, false, off), Skip);
        assert_eq!(plan_event(&abs, MoveMode::Auto, true, off), Skip);
        assert_eq!(plan_event(&rel, MoveMode::Auto, true, off), AsIs);
        // Absolute: always the recorded positions.
        assert_eq!(plan_event(&abs, MoveMode::Absolute, true, off), AsIs);
        assert_eq!(plan_event(&rel, MoveMode::Absolute, true, off), Skip);
        // Relative: the path shifted on the desktop, raw movement in games.
        assert_eq!(
            plan_event(&abs, MoveMode::Relative, false, off),
            MoveTo { x: 110, y: 15 }
        );
        assert_eq!(plan_event(&rel, MoveMode::Relative, false, off), Skip);
        assert_eq!(plan_event(&abs, MoveMode::Relative, true, off), Skip);
        assert_eq!(plan_event(&rel, MoveMode::Relative, true, off), AsIs);
        let click = MacroEventKind::Button {
            b: MouseButton::Left,
            down: true,
        };
        assert_eq!(plan_event(&click, MoveMode::Relative, false, off), AsIs);
    }

    #[test]
    fn absolute_runs_return_to_start_and_relative_runs_continue() {
        let origin = Some((500, 300));
        let cursor = Some((800, 350));
        assert_eq!(
            plan_run_start(MoveMode::Absolute, false, origin, cursor),
            (origin, (0, 0))
        );
        assert_eq!(
            plan_run_start(MoveMode::Auto, false, origin, cursor),
            (origin, (0, 0))
        );
        assert_eq!(
            plan_run_start(MoveMode::Auto, true, origin, cursor),
            (None, (0, 0))
        );
        assert_eq!(
            plan_run_start(MoveMode::Relative, false, origin, cursor),
            (None, (300, 50))
        );
        assert_eq!(
            plan_run_start(MoveMode::Relative, false, None, cursor),
            (None, (0, 0))
        );
    }

    #[test]
    fn virtual_desk_normalization_covers_edges() {
        assert_eq!(normalize_to_virtual_desk(0, 0, 1920), 0);
        assert_eq!(normalize_to_virtual_desk(1919, 0, 1920), 65535);
        assert_eq!(normalize_to_virtual_desk(-1920, -1920, 3840), 0);
        assert_eq!(normalize_to_virtual_desk(99_999, 0, 1920), 65535);
    }

    #[test]
    fn held_inputs_release_what_is_still_down() {
        let mut held = HeldInputs::default();
        let key = |vk, down| MacroEvent {
            t: 0,
            kind: MacroEventKind::Key {
                vk,
                scan: 0,
                extended: false,
                down,
            },
        };
        held.note(&key(0x57, true));
        held.note(&key(0x10, true));
        held.note(&key(0x10, false));
        held.note(&MacroEvent {
            t: 0,
            kind: MacroEventKind::Button {
                b: MouseButton::Right,
                down: true,
            },
        });
        let rel = held.drain_release_events();
        assert_eq!(rel.len(), 2);
        assert!(matches!(
            rel[0],
            MacroEventKind::Key {
                vk: 0x57,
                down: false,
                ..
            }
        ));
        assert!(held.drain_release_events().is_empty());
    }
}
