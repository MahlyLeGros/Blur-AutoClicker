//! Macro editor model.
//!
//! The editor never sees raw mouse movement: runs of movement (often
//! thousands of events) become one "move" step that can be retimed or
//! removed. Keys, buttons and the wheel become one step each, and a press
//! followed straight away by its release becomes a single "press" step with a
//! hold time. Every step carries the delay since the previous step ended.
//!
//! On the desktop the recorder logs both the cursor position and the raw
//! movement of the same gesture, interleaved, so a move step takes every
//! kind of movement and only ends at a pause or at another action.
//!
//! Pure Rust, so it can be unit tested anywhere.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};

use super::model::{Macro, MacroEvent, MacroEventKind, MouseButton, MAX_EVENTS};

/// A pause inside a run of movement longer than this starts a new move step,
/// so the pause becomes an editable delay.
pub const MOVE_SPLIT_GAP_US: u64 = 400_000;
/// Longest delay, hold or move duration the editor accepts (one hour).
pub const MAX_STEP_MS: f64 = 3_600_000.0;
/// Most steps a saved draft may hold.
pub const MAX_STEPS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PressAction {
    /// Down then up, `hold_ms` apart.
    Press,
    Down,
    Up,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Step {
    /// A run of recorded movement, kept as is and only retimed.
    #[serde(rename_all = "camelCase")]
    Move {
        /// Index range (inclusive) in the source macro's events.
        first: usize,
        last: usize,
        count: usize,
        relative: bool,
        duration_ms: f64,
        /// Absolute runs: where the cursor goes from and to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<[i32; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<[i32; 2]>,
        /// Relative runs: net movement in counts.
        #[serde(default)]
        dx: i64,
        #[serde(default)]
        dy: i64,
    },
    #[serde(rename_all = "camelCase")]
    Key {
        vk: u16,
        /// 0 for a key chosen in the editor; filled in when saved.
        #[serde(default)]
        scan: u16,
        #[serde(default)]
        extended: bool,
        action: PressAction,
        #[serde(default)]
        hold_ms: f64,
    },
    #[serde(rename_all = "camelCase")]
    Button {
        button: MouseButton,
        action: PressAction,
        #[serde(default)]
        hold_ms: f64,
    },
    #[serde(rename_all = "camelCase")]
    Wheel { delta: i32, horizontal: bool },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditStep {
    /// Time since the previous step ended (or since the start).
    pub delay_ms: f64,
    #[serde(flatten)]
    pub step: Step,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroDraft {
    pub name: String,
    /// Fingerprint of the source events; move steps point into them.
    pub base: String,
    pub steps: Vec<EditStep>,
    /// Time after the last step before the run ends.
    pub end_delay_ms: f64,
}

fn us_to_ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

fn ms_to_us(ms: f64) -> u64 {
    (ms.clamp(0.0, MAX_STEP_MS) * 1000.0).round() as u64
}

/// Identifies a macro's events, so a draft is only applied to the macro it
/// was made from.
pub fn fingerprint(mac: &Macro) -> String {
    let mut h = DefaultHasher::new();
    mac.duration_us.hash(&mut h);
    mac.events.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn is_move(kind: &MacroEventKind) -> bool {
    matches!(
        kind,
        MacroEventKind::MoveAbs { .. } | MacroEventKind::MoveRel { .. }
    )
}

fn move_step(events: &[MacroEvent], first: usize, last: usize) -> Step {
    let run = &events[first..=last];
    let (mut dx, mut dy) = (0i64, 0i64);
    let mut from = None;
    let mut to = None;
    for e in run {
        match e.kind {
            MacroEventKind::MoveRel { dx: x, dy: y } => {
                dx += i64::from(x);
                dy += i64::from(y);
            }
            MacroEventKind::MoveAbs { x, y } => {
                from.get_or_insert([x, y]);
                to = Some([x, y]);
            }
            _ => {}
        }
    }
    Step::Move {
        first,
        last,
        count: run.len(),
        // Only raw movement: a 3D game held the mouse.
        relative: from.is_none(),
        duration_ms: us_to_ms(run[run.len() - 1].t - run[0].t),
        from,
        to,
        dx,
        dy,
    }
}

/// Turns a macro into editor steps.
pub fn to_draft(mac: &Macro) -> MacroDraft {
    let ev = &mac.events;
    let mut steps = Vec::new();
    let mut prev_end = 0u64;
    let mut i = 0;
    while i < ev.len() {
        let start = ev[i].t;
        let (step, end, next) = if is_move(&ev[i].kind) {
            let mut j = i;
            while j + 1 < ev.len()
                && is_move(&ev[j + 1].kind)
                && ev[j + 1].t - ev[j].t <= MOVE_SPLIT_GAP_US
            {
                j += 1;
            }
            (move_step(ev, i, j), ev[j].t, j + 1)
        } else {
            let release = ev.get(i + 1).filter(|n| match (ev[i].kind, n.kind) {
                (
                    MacroEventKind::Key { vk, down: true, .. },
                    MacroEventKind::Key {
                        vk: v2,
                        down: false,
                        ..
                    },
                ) => vk == v2,
                (
                    MacroEventKind::Button { b, down: true },
                    MacroEventKind::Button { b: b2, down: false },
                ) => b == b2,
                _ => false,
            });
            let (action, hold, end, next) = match release {
                Some(r) => (PressAction::Press, r.t - start, r.t, i + 2),
                None => (PressAction::Down, 0, start, i + 1),
            };
            let step = match ev[i].kind {
                MacroEventKind::Key {
                    vk,
                    scan,
                    extended,
                    down,
                } => Step::Key {
                    vk,
                    scan,
                    extended,
                    action: if down { action } else { PressAction::Up },
                    hold_ms: us_to_ms(hold),
                },
                MacroEventKind::Button { b, down } => Step::Button {
                    button: b,
                    action: if down { action } else { PressAction::Up },
                    hold_ms: us_to_ms(hold),
                },
                MacroEventKind::Wheel { delta, horizontal } => Step::Wheel { delta, horizontal },
                // Moves are handled above.
                MacroEventKind::MoveAbs { .. } | MacroEventKind::MoveRel { .. } => unreachable!(),
            };
            (step, end, next)
        };
        steps.push(EditStep {
            delay_ms: us_to_ms(start.saturating_sub(prev_end)),
            step,
        });
        prev_end = end;
        i = next;
    }
    MacroDraft {
        name: mac.name.clone(),
        base: fingerprint(mac),
        steps,
        end_delay_ms: us_to_ms(mac.duration_us.saturating_sub(prev_end)),
    }
}

/// Rebuilds a macro from edited steps. `source` is the macro the draft was
/// made from; move steps copy their events from it. `scan_for` gives the scan
/// code and extended flag for keys picked in the editor.
pub fn from_draft(
    source: &Macro,
    draft: &MacroDraft,
    scan_for: impl Fn(u16) -> (u16, bool),
) -> Result<Macro, String> {
    if draft.base != fingerprint(source) {
        return Err("This macro changed since the editor opened it. Open it again.".into());
    }
    if draft.steps.len() > MAX_STEPS {
        return Err(format!("A macro can have at most {MAX_STEPS} steps"));
    }
    let mut events: Vec<MacroEvent> = Vec::new();
    let mut t = 0u64;
    let finite = |v: f64, what: &str| -> Result<u64, String> {
        if v.is_finite() && v >= 0.0 {
            Ok(ms_to_us(v))
        } else {
            Err(format!("Invalid {what}"))
        }
    };
    for s in &draft.steps {
        t += finite(s.delay_ms, "delay")?;
        match s.step {
            Step::Move {
                first,
                last,
                duration_ms,
                ..
            } => {
                let run = source
                    .events
                    .get(first..=last)
                    .filter(|r| r.iter().all(|e| is_move(&e.kind)))
                    .ok_or("A mouse move does not match the recording")?;
                let span = run[run.len() - 1].t - run[0].t;
                let target = finite(duration_ms, "move duration")?;
                for e in run {
                    let offset = e.t - run[0].t;
                    let scaled = if span == 0 {
                        0
                    } else {
                        (offset as u128 * target as u128 / span as u128) as u64
                    };
                    events.push(MacroEvent {
                        t: t + scaled,
                        kind: e.kind,
                    });
                }
                t += if span == 0 { 0 } else { target };
            }
            Step::Key {
                vk,
                scan,
                extended,
                action,
                hold_ms,
            } => {
                if vk == 0 || vk > 0xFE {
                    return Err("Invalid key".into());
                }
                let (scan, extended) = if scan == 0 {
                    scan_for(vk)
                } else {
                    (scan, extended)
                };
                let key = |down| MacroEventKind::Key {
                    vk,
                    scan,
                    extended,
                    down,
                };
                push_press(&mut events, &mut t, action, finite(hold_ms, "hold")?, key);
            }
            Step::Button {
                button,
                action,
                hold_ms,
            } => {
                let hold = finite(hold_ms, "hold")?;
                push_press(&mut events, &mut t, action, hold, |down| {
                    MacroEventKind::Button { b: button, down }
                });
            }
            Step::Wheel { delta, horizontal } => {
                if delta == 0 || delta.unsigned_abs() > 120 * 100 {
                    return Err("Invalid wheel amount".into());
                }
                events.push(MacroEvent {
                    t,
                    kind: MacroEventKind::Wheel { delta, horizontal },
                });
            }
        }
        if events.len() > MAX_EVENTS {
            return Err(format!("macro has too many events (max {MAX_EVENTS})"));
        }
    }
    let duration_us = t + finite(draft.end_delay_ms, "end delay")?;
    let mut mac = Macro::new(draft.name.clone(), duration_us, events);
    mac.start_pos = source.start_pos;
    mac.validate()?;
    Ok(mac)
}

fn push_press(
    events: &mut Vec<MacroEvent>,
    t: &mut u64,
    action: PressAction,
    hold_us: u64,
    kind: impl Fn(bool) -> MacroEventKind,
) {
    match action {
        PressAction::Down => events.push(MacroEvent {
            t: *t,
            kind: kind(true),
        }),
        PressAction::Up => events.push(MacroEvent {
            t: *t,
            kind: kind(false),
        }),
        PressAction::Press => {
            events.push(MacroEvent {
                t: *t,
                kind: kind(true),
            });
            *t += hold_us;
            events.push(MacroEvent {
                t: *t,
                kind: kind(false),
            });
        }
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
            scan: 30,
            extended: false,
            down,
        }
    }
    fn rel(dx: i32) -> MacroEventKind {
        MacroEventKind::MoveRel { dx, dy: 1 }
    }
    fn sample() -> Macro {
        let mut events = vec![ev(100_000, key(0x41, true)), ev(180_000, key(0x41, false))];
        for i in 0..1000u64 {
            let t = 200_000 + i * 1_000;
            events.push(ev(t, rel(2)));
            // The desktop recorder logs the cursor position too.
            if i % 2 == 0 {
                let x = i as i32;
                events.push(ev(t, MacroEventKind::MoveAbs { x, y: 5 }));
            }
        }
        events.push(ev(1_700_000, rel(5)));
        events.push(ev(1_750_000, key(0x57, true)));
        events.push(ev(1_800_000, rel(1)));
        events.push(ev(1_850_000, key(0x57, false)));
        Macro::new("m", 2_000_000, events)
    }

    #[test]
    fn movement_is_grouped_and_presses_are_paired() {
        let d = to_draft(&sample());
        let kinds: Vec<&str> = d
            .steps
            .iter()
            .map(|s| match &s.step {
                Step::Move { .. } => "move",
                Step::Key {
                    action: PressAction::Press,
                    ..
                } => "press",
                Step::Key {
                    action: PressAction::Down,
                    ..
                } => "down",
                Step::Key { .. } => "up",
                _ => "other",
            })
            .collect();
        // Cursor and raw movement form one step; the 500 ms pause splits it.
        assert_eq!(kinds, ["press", "move", "move", "down", "move", "up"]);
        assert_eq!(d.steps[0].delay_ms, 100.0);
        match d.steps[0].step {
            Step::Key { hold_ms, .. } => assert_eq!(hold_ms, 80.0),
            _ => unreachable!(),
        }
        match d.steps[1].step {
            Step::Move {
                count,
                dx,
                duration_ms,
                relative,
                from,
                to,
                ..
            } => {
                assert_eq!((count, dx), (1500, 2000));
                assert_eq!(duration_ms, 999.0);
                assert!(!relative);
                assert_eq!((from, to), (Some([0, 5]), Some([998, 5])));
            }
            _ => unreachable!(),
        }
        assert_eq!(d.end_delay_ms, 150.0);
        match d.steps[2].step {
            Step::Move { relative, .. } => assert!(relative),
            _ => unreachable!(),
        }
    }

    #[test]
    fn unedited_draft_rebuilds_the_same_macro() {
        let src = sample();
        let back = from_draft(&src, &to_draft(&src), |_| (0, false)).unwrap();
        assert_eq!(back.events, src.events);
        assert_eq!(back.duration_us, src.duration_us);
    }

    #[test]
    fn edits_retime_moves_and_change_keys() {
        let src = sample();
        let mut d = to_draft(&src);
        d.steps[0].delay_ms = 0.0;
        if let Step::Key { vk, scan, .. } = &mut d.steps[0].step {
            *vk = 0x42;
            *scan = 0;
        }
        if let Step::Move { duration_ms, .. } = &mut d.steps[1].step {
            *duration_ms = 499.5;
        }
        d.steps.remove(2);
        let out = from_draft(&src, &d, |vk| (vk + 1, true)).unwrap();
        assert_eq!(
            out.events[0].kind,
            MacroEventKind::Key {
                vk: 0x42,
                scan: 0x43,
                extended: true,
                down: true
            }
        );
        assert_eq!(out.events[0].t, 0);
        // Move starts 20 ms after the release and now lasts half as long.
        assert_eq!(out.events[2].t, 100_000);
        assert_eq!(out.events[1501].t, 100_000 + 499_500);
        assert_eq!(out.events.len(), src.events.len() - 1);
    }

    #[test]
    fn stale_or_broken_drafts_are_refused() {
        let src = sample();
        let mut d = to_draft(&src);
        d.base = "0".into();
        assert!(from_draft(&src, &d, |_| (0, false)).is_err());
        let mut d = to_draft(&src);
        if let Step::Move { last, .. } = &mut d.steps[1].step {
            *last = 99_999;
        }
        assert!(from_draft(&src, &d, |_| (0, false)).is_err());
        let mut d = to_draft(&src);
        d.steps[0].delay_ms = f64::NAN;
        assert!(from_draft(&src, &d, |_| (0, false)).is_err());
    }

    #[test]
    fn draft_json_uses_camel_case() {
        let d = to_draft(&sample());
        let json = serde_json::to_string(&d.steps[0]).unwrap();
        assert!(json.contains("\"type\":\"key\""), "{json}");
        assert!(json.contains("\"holdMs\":80.0"), "{json}");
        assert!(json.contains("\"delayMs\":100.0"), "{json}");
    }
}
