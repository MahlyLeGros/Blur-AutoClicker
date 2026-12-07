// Types and helpers for the Macro tab. The Rust side lives in
// src-tauri/src/macros; these mirror its serde payloads.

export type MacroState = "idle" | "recording" | "playing";
export type MoveMode = "auto" | "absolute" | "relative";

export interface MacroStatus {
  state: MacroState;
  hasMacro: boolean;
  eventCount: number;
  durationMs: number;
  run: number;
  message: string | null;
}

export interface PlaybackOptions {
  speed: number;
  /** 0 = loop until stopped. */
  repeat: number;
  repeatGapMs: number;
  moveMode: MoveMode;
}

export interface MacroSettings {
  recordHotkey: string;
  playHotkey: string;
  playback: PlaybackOptions;
}

export const MACRO_STATUS_EVENT = "macro-status";

export const SPEED_MIN = 0.1;
export const SPEED_MAX = 20;
export const REPEAT_MAX = 100_000;
export const GAP_MAX_MS = 3_600_000;

export const DEFAULT_MACRO_STATUS: MacroStatus = {
  state: "idle",
  hasMacro: false,
  eventCount: 0,
  durationMs: 0,
  run: 0,
  message: null,
};

export const DEFAULT_MACRO_SETTINGS: MacroSettings = {
  recordHotkey: "f9",
  playHotkey: "f10",
  playback: { speed: 1, repeat: 1, repeatGapMs: 0, moveMode: "auto" },
};

export const MOVE_MODE_OPTIONS: readonly {
  value: MoveMode;
  label: string;
  hint: string;
}[] = [
  {
    value: "auto",
    label: "Auto",
    hint: "Absolute on the desktop, relative in games that take over the mouse.",
  },
  {
    value: "absolute",
    label: "Absolute",
    hint: "Each run starts back where the recording started and uses the exact recorded positions, like TinyTask.",
  },
  {
    value: "relative",
    label: "Relative",
    hint: "Each run replays the same moves from wherever the mouse is now. Also works in games that lock the cursor.",
  },
];

export const MACRO_FILE_FILTERS = [
  { name: "Blur macro", extensions: ["blurmacro"] },
];

export function clampNumber(value: number, min: number, max: number) {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, value));
}

export function sanitizePlayback(p: PlaybackOptions): PlaybackOptions {
  return {
    speed: clampNumber(p.speed, SPEED_MIN, SPEED_MAX),
    repeat: Math.round(clampNumber(p.repeat, 0, REPEAT_MAX)),
    repeatGapMs: Math.round(clampNumber(p.repeatGapMs, 0, GAP_MAX_MS)),
    moveMode: MOVE_MODE_OPTIONS.some((o) => o.value === p.moveMode)
      ? p.moveMode
      : "auto",
  };
}

/** 83_456 ms -> "1:23.4" ; 4_200 ms -> "4.2 s" */
export function formatDuration(ms: number): string {
  const safe = Math.max(0, Math.round(ms));
  if (safe < 60_000) return `${(safe / 1000).toFixed(1)} s`;
  const minutes = Math.floor(safe / 60_000);
  const seconds = ((safe % 60_000) / 1000).toFixed(1).padStart(4, "0");
  return `${minutes}:${seconds}`;
}

export function describeStatus(status: MacroStatus, repeat: number): string {
  switch (status.state) {
    case "recording":
      return `Recording… ${status.eventCount.toLocaleString()} events`;
    case "playing":
      return repeat === 0
        ? `Playing (run ${status.run}, looping)`
        : `Playing (run ${status.run} of ${repeat})`;
    default:
      if (!status.hasMacro) return "No macro yet. Record one or load a file.";
      return `Ready: ${status.eventCount.toLocaleString()} events, ${formatDuration(status.durationMs)}`;
  }
}

export function defaultMacroFileName(date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `macro-${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}.blurmacro`;
}
