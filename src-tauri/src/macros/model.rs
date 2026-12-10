//! Macro file format and the in-memory recording buffer.
//!
//! Pure Rust with no Windows calls, so the format and the coalescing rules can
//! be unit tested anywhere.

use serde::{Deserialize, Serialize};

pub const MACRO_FILE_TYPE: &str = "blur-autoclicker-macro";
pub const MACRO_FORMAT_VERSION: u32 = 1;

/// Hard cap so a forgotten recording (or a hostile file) cannot eat all memory.
/// At 1000 Hz raw mouse input this is still more than an hour of movement.
pub const MAX_EVENTS: usize = 5_000_000;

/// Relative moves closer together than this are merged into one event.
pub const REL_COALESCE_US: u64 = 1_000;
/// Absolute moves closer together than this replace the previous one.
pub const ABS_COALESCE_US: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "camelCase")]
pub enum MacroEventKind {
    /// Cursor position in virtual-screen pixels (desktop use, visible cursor).
    MoveAbs {
        x: i32,
        y: i32,
    },
    /// Raw mouse movement in counts (games that lock or hide the cursor).
    MoveRel {
        dx: i32,
        dy: i32,
    },
    Button {
        b: MouseButton,
        down: bool,
    },
    Wheel {
        delta: i32,
        horizontal: bool,
    },
    /// `scan` and `extended` are replayed as scan codes, which games read.
    Key {
        vk: u16,
        scan: u16,
        extended: bool,
        down: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MacroEvent {
    /// Microseconds since the recording started.
    pub t: u64,
    #[serde(flatten)]
    pub kind: MacroEventKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Macro {
    #[serde(rename = "type")]
    pub file_type: String,
    pub version: u32,
    #[serde(default)]
    pub name: String,
    /// Microseconds from the start to the moment recording stopped.
    pub duration_us: u64,
    pub events: Vec<MacroEvent>,
    /// Cursor position (virtual-screen pixels) when recording started. Absolute
    /// playback returns here at the start of every run; relative playback
    /// shifts the whole path so it starts from wherever the cursor is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_pos: Option<[i32; 2]>,
}

impl Macro {
    /// True when the macro replays any of these keys. Its hotkeys can then
    /// only be trusted from physical input while it plays.
    pub fn presses_any(&self, vks: &[u16]) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e.kind, MacroEventKind::Key { vk, .. } if vks.contains(&vk)))
    }

    pub fn new(name: impl Into<String>, duration_us: u64, events: Vec<MacroEvent>) -> Self {
        Self {
            file_type: MACRO_FILE_TYPE.to_string(),
            version: MACRO_FORMAT_VERSION,
            name: name.into(),
            duration_us,
            events,
            start_pos: None,
        }
    }

    pub fn with_start_pos(mut self, pos: Option<(i32, i32)>) -> Self {
        self.start_pos = pos.map(|(x, y)| [x, y]);
        self
    }

    /// Where the recorded path starts: the saved start position, or the first
    /// recorded cursor position for older files.
    pub fn path_origin(&self) -> Option<(i32, i32)> {
        self.start_pos.map(|[x, y]| (x, y)).or_else(|| {
            self.events.iter().find_map(|e| match e.kind {
                MacroEventKind::MoveAbs { x, y } => Some((x, y)),
                _ => None,
            })
        })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("macro could not be written: {e}"))
    }

    pub fn from_json(body: &str) -> Result<Self, String> {
        let parsed: Macro =
            serde_json::from_str(body).map_err(|e| format!("macro file could not be read: {e}"))?;
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.file_type != MACRO_FILE_TYPE {
            return Err("this file is not a Blur AutoClicker macro".into());
        }
        if self.version == 0 || self.version > MACRO_FORMAT_VERSION {
            return Err(format!(
                "macro format version {} is not supported (max {MACRO_FORMAT_VERSION})",
                self.version
            ));
        }
        if self.events.len() > MAX_EVENTS {
            return Err(format!("macro has too many events (max {MAX_EVENTS})"));
        }
        let mut last = 0u64;
        for ev in &self.events {
            if ev.t < last {
                return Err("macro events are not in time order".into());
            }
            last = ev.t;
        }
        if last > self.duration_us {
            return Err("macro duration is shorter than its last event".into());
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// Collects events while recording and keeps the buffer compact.
#[derive(Debug, Default)]
pub struct RecordingBuffer {
    events: Vec<MacroEvent>,
    truncated: bool,
}

impl RecordingBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn push(&mut self, ev: MacroEvent) {
        // Timestamps from two input sources (hook and raw input) can arrive a
        // hair out of order. Clamp so the buffer stays sorted.
        let t = self.events.last().map_or(ev.t, |l| ev.t.max(l.t));
        let ev = MacroEvent { t, kind: ev.kind };

        if let Some(last) = self.events.last_mut() {
            match (&mut last.kind, ev.kind) {
                (
                    MacroEventKind::MoveRel { dx, dy },
                    MacroEventKind::MoveRel { dx: ndx, dy: ndy },
                ) if ev.t - last.t < REL_COALESCE_US => {
                    *dx = dx.saturating_add(ndx);
                    *dy = dy.saturating_add(ndy);
                    return;
                }
                (MacroEventKind::MoveAbs { .. }, MacroEventKind::MoveAbs { .. })
                    if ev.t - last.t < ABS_COALESCE_US =>
                {
                    last.kind = ev.kind;
                    return;
                }
                _ => {}
            }
        }

        if self.events.len() >= MAX_EVENTS {
            self.truncated = true;
            return;
        }
        self.events.push(ev);
    }

    /// Merges events from another source (time ordered) into the buffer,
    /// keeping time order. Events at the same time keep the buffer's first.
    pub fn merge_events(&mut self, other: Vec<MacroEvent>) {
        let mine = std::mem::take(&mut self.events);
        let mut merged = Vec::with_capacity(mine.len() + other.len());
        let (mut a, mut b) = (mine.into_iter().peekable(), other.into_iter().peekable());
        loop {
            let take_mine = match (a.peek(), b.peek()) {
                (Some(x), Some(y)) => x.t <= y.t,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let next = if take_mine { a.next() } else { b.next() };
            merged.extend(next);
        }
        merged.truncate(MAX_EVENTS);
        self.events = merged;
    }

    /// Drops the stop hotkey from the end of the recording, plus any mouse
    /// movement after it was pressed. Only the tail after the last "real"
    /// event (click, wheel, other key) is looked at.
    pub fn strip_trailing_keys(&mut self, vks: &[u16]) {
        let is_hotkey =
            |e: &MacroEvent| matches!(e.kind, MacroEventKind::Key { vk, .. } if vks.contains(&vk));
        let is_move = |e: &MacroEvent| {
            matches!(
                e.kind,
                MacroEventKind::MoveAbs { .. } | MacroEventKind::MoveRel { .. }
            )
        };
        let tail_start = self
            .events
            .iter()
            .rposition(|e| !is_hotkey(e) && !is_move(e))
            .map_or(0, |i| i + 1);
        if let Some(offset) = self.events[tail_start..].iter().position(is_hotkey) {
            self.events.truncate(tail_start + offset);
        }
    }

    /// Drops leading key events for `vks` (the start hotkey still being held or
    /// released when recording begins).
    pub fn strip_leading_keys(&mut self, vks: &[u16]) {
        let keep_from = self
            .events
            .iter()
            .position(|e| !matches!(e.kind, MacroEventKind::Key { vk, .. } if vks.contains(&vk)))
            .unwrap_or(self.events.len());
        self.events.drain(..keep_from);
    }

    pub fn finish(self, name: impl Into<String>, duration_us: u64) -> Macro {
        let last = self.events.last().map_or(0, |e| e.t);
        Macro::new(name, duration_us.max(last), self.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(t: u64, kind: MacroEventKind) -> MacroEvent {
        MacroEvent { t, kind }
    }

    fn key(vk: u16, down: bool) -> MacroEventKind {
        MacroEventKind::Key {
            vk,
            scan: 0,
            extended: false,
            down,
        }
    }

    #[test]
    fn merged_events_stay_in_time_order() {
        let mut b = RecordingBuffer::new();
        b.push(ev(0, MacroEventKind::MoveRel { dx: 1, dy: 0 }));
        b.push(ev(5_000, MacroEventKind::MoveRel { dx: 1, dy: 0 }));
        b.merge_events(vec![
            ev(2_000, key(0x41, true)),
            ev(9_000, key(0x41, false)),
        ]);
        let times: Vec<u64> = b.finish("t", 9_000).events.iter().map(|e| e.t).collect();
        assert_eq!(times, [0, 2_000, 5_000, 9_000]);
    }

    #[test]
    fn presses_any_finds_replayed_keys() {
        let m = Macro::new(
            "t",
            10,
            vec![ev(0, key(0x41, true)), ev(5, key(0x41, false))],
        );
        assert!(m.presses_any(&[0x41]));
        assert!(!m.presses_any(&[0x79]));
    }

    #[test]
    fn relative_moves_within_window_are_summed() {
        let mut b = RecordingBuffer::new();
        b.push(ev(0, MacroEventKind::MoveRel { dx: 1, dy: 2 }));
        b.push(ev(500, MacroEventKind::MoveRel { dx: 3, dy: -1 }));
        b.push(ev(2_000, MacroEventKind::MoveRel { dx: 1, dy: 1 }));
        let m = b.finish("t", 2_000);
        assert_eq!(m.events.len(), 2);
        assert_eq!(m.events[0].kind, MacroEventKind::MoveRel { dx: 4, dy: 1 });
    }

    #[test]
    fn absolute_moves_within_window_keep_latest() {
        let mut b = RecordingBuffer::new();
        b.push(ev(0, MacroEventKind::MoveAbs { x: 1, y: 1 }));
        b.push(ev(10, MacroEventKind::MoveAbs { x: 5, y: 6 }));
        let m = b.finish("t", 10);
        assert_eq!(m.events.len(), 1);
        assert_eq!(m.events[0].kind, MacroEventKind::MoveAbs { x: 5, y: 6 });
    }

    #[test]
    fn clicks_are_never_merged() {
        let mut b = RecordingBuffer::new();
        let down = MacroEventKind::Button {
            b: MouseButton::Left,
            down: true,
        };
        b.push(ev(0, down));
        b.push(ev(1, down));
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn out_of_order_timestamps_are_clamped() {
        let mut b = RecordingBuffer::new();
        b.push(ev(5_000, key(65, true)));
        b.push(ev(4_000, key(65, false)));
        let m = b.finish("t", 0);
        assert_eq!(m.events[1].t, 5_000);
        assert!(m.validate().is_ok());
        assert_eq!(m.duration_us, 5_000);
    }

    #[test]
    fn json_round_trip() {
        let mut b = RecordingBuffer::new();
        b.push(ev(0, MacroEventKind::MoveAbs { x: -10, y: 20 }));
        b.push(ev(1_500, MacroEventKind::MoveRel { dx: 3, dy: 4 }));
        b.push(ev(
            3_000,
            MacroEventKind::Button {
                b: MouseButton::X2,
                down: true,
            },
        ));
        b.push(ev(
            4_000,
            MacroEventKind::Wheel {
                delta: -120,
                horizontal: false,
            },
        ));
        b.push(ev(
            5_000,
            MacroEventKind::Key {
                vk: 0x57,
                scan: 0x11,
                extended: false,
                down: true,
            },
        ));
        let m = b.finish("demo", 6_000);
        let json = m.to_json().unwrap();
        assert!(json.contains("\"k\":\"moveRel\""));
        let back = Macro::from_json(&json).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn rejects_foreign_and_unsorted_files() {
        assert!(
            Macro::from_json(r#"{"type":"x","version":1,"durationUs":0,"events":[]}"#).is_err()
        );
        let unsorted = r#"{"type":"blur-autoclicker-macro","version":1,"durationUs":10,
            "events":[{"t":5,"k":"wheel","delta":1,"horizontal":false},
                      {"t":1,"k":"wheel","delta":1,"horizontal":false}]}"#;
        assert!(Macro::from_json(unsorted).is_err());
        let future = r#"{"type":"blur-autoclicker-macro","version":99,"durationUs":0,"events":[]}"#;
        assert!(Macro::from_json(future).is_err());
    }

    #[test]
    fn start_position_round_trips_and_is_optional() {
        let m = Macro::new("t", 0, vec![]).with_start_pos(Some((-5, 7)));
        let back = Macro::from_json(&m.to_json().unwrap()).unwrap();
        assert_eq!(back.path_origin(), Some((-5, 7)));
        let old = r#"{"type":"blur-autoclicker-macro","version":1,"durationUs":5,
            "events":[{"t":1,"k":"moveAbs","x":3,"y":4}]}"#;
        let old = Macro::from_json(old).unwrap();
        assert_eq!(old.start_pos, None);
        assert_eq!(old.path_origin(), Some((3, 4)));
    }

    #[test]
    fn strips_stop_hotkey_at_the_end() {
        let mut b = RecordingBuffer::new();
        b.push(ev(0, key(65, true)));
        b.push(ev(10_000, key(65, false)));
        b.push(ev(20_000, key(0x78, true)));
        b.push(ev(25_000, MacroEventKind::MoveRel { dx: 1, dy: 0 }));
        b.strip_trailing_keys(&[0x78]);
        let m = b.finish("t", 30_000);
        assert_eq!(m.events.len(), 2);
        assert_eq!(m.events[1].kind, key(65, false));
    }

    #[test]
    fn strips_start_hotkey_at_the_beginning() {
        let mut b = RecordingBuffer::new();
        b.push(ev(0, key(0x78, false)));
        b.push(ev(10_000, key(65, true)));
        b.strip_leading_keys(&[0x78]);
        assert_eq!(b.len(), 1);
    }
}
