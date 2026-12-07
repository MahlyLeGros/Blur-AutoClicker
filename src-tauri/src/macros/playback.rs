//! Playback rules that do not touch Windows: options, timing and which kind
//! of mouse movement to replay.

use super::model::{MacroEvent, MacroEventKind, MouseButton};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 20.0;
pub const MAX_REPEAT_GAP_MS: u64 = 3_600_000;

/// How mouse movement replays. Chosen separately for the desktop and for
/// games that hold the mouse (3D games: cursor hidden or locked).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoveMode {
    /// Every run ends back where the recording started: the cursor on the
    /// desktop, the camera in a game.
    Absolute,
    /// Every run replays the same moves from wherever the mouse (or camera)
    /// is, without going back.
    Relative,
}

fn default_desktop_move() -> MoveMode {
    MoveMode::Absolute
}

fn default_game_move() -> MoveMode {
    MoveMode::Relative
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
    /// Mouse mode on the desktop and in 2D games (cursor visible).
    #[serde(default = "default_desktop_move")]
    pub desktop_move: MoveMode,
    /// Mouse mode in 3D games that hold the mouse.
    #[serde(default = "default_game_move")]
    pub game_move: MoveMode,
}

impl Default for PlaybackOptions {
    fn default() -> Self {
        Self {
            speed: 1.0,
            repeat: 1,
            repeat_gap_ms: 0,
            desktop_move: default_desktop_move(),
            game_move: default_game_move(),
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
            repeat_gap_ms: self.repeat_gap_ms.min(MAX_REPEAT_GAP_MS),
            ..self
        }
    }

    pub fn loops_forever(&self) -> bool {
        self.repeat == 0
    }

    pub fn has_more_after(&self, finished_runs: u32) -> bool {
        self.loops_forever() || finished_runs < self.repeat
    }

    /// The mode that applies right now.
    pub fn mode_for(&self, mouse_captured: bool) -> MoveMode {
        if mouse_captured {
            self.game_move
        } else {
            self.desktop_move
        }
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

/// Decides how a recorded event plays. `mouse_captured` means a 3D game holds
/// the mouse: there only raw movement turns the camera, so it is replayed in
/// both modes (Absolute undoes it at the end of the run, see `undo_steps`).
/// On the desktop, Absolute uses the recorded positions and Relative shifts
/// them by `offset`. Non-movement events always play.
pub fn plan_event(
    kind: &MacroEventKind,
    opts: &PlaybackOptions,
    mouse_captured: bool,
    offset: (i32, i32),
) -> Playable {
    match *kind {
        MacroEventKind::MoveAbs { .. } if mouse_captured => Playable::Skip,
        MacroEventKind::MoveAbs { x, y } => match opts.desktop_move {
            MoveMode::Absolute => Playable::AsIs,
            MoveMode::Relative => Playable::MoveTo {
                x: x.saturating_add(offset.0),
                y: y.saturating_add(offset.1),
            },
        },
        MacroEventKind::MoveRel { .. } if mouse_captured => Playable::AsIs,
        MacroEventKind::MoveRel { .. } => Playable::Skip,
        _ => Playable::AsIs,
    }
}

/// What to do as a run starts on the desktop: Absolute moves the cursor back
/// to where the recording started, Relative computes the offset that shifts
/// the path to start from the cursor. In a 3D game nothing happens here.
pub fn plan_run_start(
    opts: &PlaybackOptions,
    mouse_captured: bool,
    origin: Option<(i32, i32)>,
    cursor: Option<(i32, i32)>,
) -> (Option<(i32, i32)>, (i32, i32)) {
    if mouse_captured {
        return (None, (0, 0));
    }
    match opts.desktop_move {
        MoveMode::Absolute => (origin, (0, 0)),
        MoveMode::Relative => match (origin, cursor) {
            (Some((ox, oy)), Some((cx, cy))) => (None, (cx - ox, cy - oy)),
            _ => (None, (0, 0)),
        },
    }
}

/// Whether a finished run undoes the raw movement it sent in a 3D game, so
/// the camera is back where the recording started.
pub fn returns_to_start_in_games(opts: &PlaybackOptions) -> bool {
    opts.game_move == MoveMode::Absolute
}

/// Splits the opposite of `net` into steps of at most `max_step` counts per
/// axis, so a game does not drop or clamp one huge jump.
pub fn undo_steps(net: (i64, i64), max_step: i32) -> Vec<(i32, i32)> {
    let max = i64::from(max_step.max(1));
    let (mut x, mut y) = (-net.0, -net.1);
    let mut out = Vec::new();
    while x != 0 || y != 0 {
        let sx = x.clamp(-max, max);
        let sy = y.clamp(-max, max);
        out.push((sx as i32, sy as i32));
        x -= sx;
        y -= sy;
    }
    out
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
            ..Default::default()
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
    fn old_settings_without_modes_get_defaults() {
        let o: PlaybackOptions =
            serde_json::from_str(r#"{"speed":2.0,"repeat":0,"repeatGapMs":5,"moveMode":"auto"}"#)
                .unwrap();
        assert_eq!(o.desktop_move, MoveMode::Absolute);
        assert_eq!(o.game_move, MoveMode::Relative);
        assert_eq!(o.speed, 2.0);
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

    fn opts(desktop: MoveMode, game: MoveMode) -> PlaybackOptions {
        PlaybackOptions {
            desktop_move: desktop,
            game_move: game,
            ..Default::default()
        }
    }

    #[test]
    fn desktop_modes() {
        use MoveMode::*;
        use Playable::*;
        let abs = MacroEventKind::MoveAbs { x: 10, y: 20 };
        let rel = MacroEventKind::MoveRel { dx: 1, dy: 0 };
        let off = (100, -5);
        assert_eq!(
            plan_event(&abs, &opts(Absolute, Relative), false, off),
            AsIs
        );
        assert_eq!(
            plan_event(&abs, &opts(Relative, Absolute), false, off),
            MoveTo { x: 110, y: 15 }
        );
        assert_eq!(
            plan_event(&rel, &opts(Absolute, Absolute), false, off),
            Skip
        );
        assert_eq!(
            plan_event(&rel, &opts(Relative, Relative), false, off),
            Skip
        );
        let click = MacroEventKind::Button {
            b: MouseButton::Left,
            down: true,
        };
        assert_eq!(
            plan_event(&click, &opts(Relative, Relative), false, off),
            AsIs
        );
    }

    #[test]
    fn game_modes_replay_raw_movement_and_only_absolute_returns() {
        use MoveMode::*;
        use Playable::*;
        let abs = MacroEventKind::MoveAbs { x: 10, y: 20 };
        let rel = MacroEventKind::MoveRel { dx: 1, dy: 0 };
        for game in [Absolute, Relative] {
            assert_eq!(plan_event(&abs, &opts(Absolute, game), true, (0, 0)), Skip);
            assert_eq!(plan_event(&rel, &opts(Absolute, game), true, (0, 0)), AsIs);
        }
        assert!(returns_to_start_in_games(&opts(Relative, Absolute)));
        assert!(!returns_to_start_in_games(&opts(Absolute, Relative)));
        assert_eq!(opts(Absolute, Relative).mode_for(true), Relative);
        assert_eq!(opts(Absolute, Relative).mode_for(false), Absolute);
    }

    #[test]
    fn undo_reverses_net_movement_in_small_steps() {
        let steps = undo_steps((250, -30), 100);
        assert_eq!(steps, vec![(-100, 30), (-100, 0), (-50, 0)]);
        let total: (i32, i32) = steps.iter().fold((0, 0), |a, s| (a.0 + s.0, a.1 + s.1));
        assert_eq!(total, (-250, 30));
        assert!(undo_steps((0, 0), 100).is_empty());
    }

    #[test]
    fn desktop_absolute_returns_to_start_and_relative_continues() {
        use MoveMode::*;
        let origin = Some((500, 300));
        let cursor = Some((800, 350));
        assert_eq!(
            plan_run_start(&opts(Absolute, Relative), false, origin, cursor),
            (origin, (0, 0))
        );
        assert_eq!(
            plan_run_start(&opts(Relative, Absolute), false, origin, cursor),
            (None, (300, 50))
        );
        assert_eq!(
            plan_run_start(&opts(Relative, Absolute), false, None, cursor),
            (None, (0, 0))
        );
        // In a 3D game the cursor is locked: never jump it.
        assert_eq!(
            plan_run_start(&opts(Absolute, Absolute), true, origin, cursor),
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
