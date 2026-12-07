// Types and helpers for the Macro tab. The Rust side lives in
// src-tauri/src/macros; these mirror its serde payloads.

export type MacroState = "idle" | "recording" | "playing";
export type MoveMode = "absolute" | "relative";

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
  /** Desktop and 2D games (cursor visible). */
  desktopMove: MoveMode;
  /** 3D games that hold the mouse. */
  gameMove: MoveMode;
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
  playback: {
    speed: 1,
    repeat: 1,
    repeatGapMs: 0,
    desktopMove: "absolute",
    gameMove: "relative",
  },
};

export const MOVE_MODE_OPTIONS: readonly {
  value: MoveMode;
  label: string;
}[] = [
  { value: "absolute", label: "Absolute" },
  { value: "relative", label: "Relative" },
];

/** One line explaining the two chosen modes. */
export function describeMoveModes(desktop: MoveMode, game: MoveMode): string {
  const d =
    desktop === "absolute"
      ? "desktop: each run ends back where the recording started"
      : "desktop: each run continues from the cursor";
  const g =
    game === "absolute"
      ? "3D games: the camera turns back to where it started"
      : "3D games: the camera continues from where it is";
  return `On the ${d}. In ${g}.`;
}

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
    desktopMove: p.desktopMove === "relative" ? "relative" : "absolute",
    gameMove: p.gameMove === "absolute" ? "absolute" : "relative",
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
