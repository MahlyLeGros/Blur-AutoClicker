// Macro editor model. Mirrors src-tauri/src/macros/edit.rs: mouse movement
// arrives already grouped into "move" steps, so a recording with thousands of
// mouse events stays a short, readable list.

export type PressAction = "press" | "down" | "up";
export type MouseButtonName = "left" | "right" | "middle" | "x1" | "x2";

export type MoveStep = {
  type: "move";
  first: number;
  last: number;
  count: number;
  relative: boolean;
  durationMs: number;
  from?: [number, number];
  to?: [number, number];
  dx: number;
  dy: number;
};

export type KeyStep = {
  type: "key";
  vk: number;
  /** 0 for a key picked in the editor; the app fills it in on save. */
  scan: number;
  extended: boolean;
  action: PressAction;
  holdMs: number;
};

export type ButtonStep = {
  type: "button";
  button: MouseButtonName;
  action: PressAction;
  holdMs: number;
};

export type WheelStep = { type: "wheel"; delta: number; horizontal: boolean };

export type Step = MoveStep | KeyStep | ButtonStep | WheelStep;
export type EditStep = Step & { delayMs: number };

export interface MacroDraft {
  name: string;
  base: string;
  steps: EditStep[];
  endDelayMs: number;
}

export const STEP_MS_MAX = 3_600_000;
export const WHEEL_NOTCH = 120;
export const WHEEL_NOTCHES_MAX = 100;

export const PRESS_ACTIONS: readonly { value: PressAction; label: string }[] = [
  { value: "press", label: "Press" },
  { value: "down", label: "Hold down" },
  { value: "up", label: "Release" },
];

export const MOUSE_BUTTONS: readonly {
  value: MouseButtonName;
  label: string;
}[] = [
  { value: "left", label: "Left click" },
  { value: "right", label: "Right click" },
  { value: "middle", label: "Middle click" },
  { value: "x1", label: "Back button" },
  { value: "x2", label: "Forward button" },
];

const NAMED_KEYS: Record<number, string> = {
  0x08: "Backspace",
  0x09: "Tab",
  0x0d: "Enter",
  0x10: "Shift",
  0x11: "Ctrl",
  0x12: "Alt",
  0x13: "Pause",
  0x14: "Caps Lock",
  0x1b: "Esc",
  0x20: "Space",
  0x21: "Page Up",
  0x22: "Page Down",
  0x23: "End",
  0x24: "Home",
  0x25: "Left",
  0x26: "Up",
  0x27: "Right",
  0x28: "Down",
  0x2c: "Print Screen",
  0x2d: "Insert",
  0x2e: "Delete",
  0x5b: "Win",
  0x5c: "Right Win",
  0x5d: "Menu",
  0x6a: "Num *",
  0x6b: "Num +",
  0x6d: "Num -",
  0x6e: "Num .",
  0x6f: "Num /",
  0x90: "Num Lock",
  0x91: "Scroll Lock",
  0xa0: "Left Shift",
  0xa1: "Right Shift",
  0xa2: "Left Ctrl",
  0xa3: "Right Ctrl",
  0xa4: "Left Alt",
  0xa5: "Right Alt",
  0xba: ";",
  0xbb: "=",
  0xbc: ",",
  0xbd: "-",
  0xbe: ".",
  0xbf: "/",
  0xc0: "`",
  0xdb: "[",
  0xdc: "\\",
  0xdd: "]",
  0xde: "'",
  0xe2: "<",
};

/** Windows virtual-key code -> readable name. */
export function keyName(vk: number): string {
  if (vk >= 0x30 && vk <= 0x39) return String.fromCharCode(vk);
  if (vk >= 0x41 && vk <= 0x5a) return String.fromCharCode(vk);
  if (vk >= 0x60 && vk <= 0x69) return `Num ${vk - 0x60}`;
  if (vk >= 0x70 && vk <= 0x87) return `F${vk - 0x6f}`;
  return NAMED_KEYS[vk] ?? `Key ${vk}`;
}

/**
 * Virtual-key code for a browser key event. `keyCode` matches the Windows
 * code for nearly every key in WebView2; left/right modifiers come from
 * `code`.
 */
export function vkFromKeyEvent(event: {
  keyCode: number;
  code: string;
}): number | null {
  const sided: Record<string, number> = {
    ShiftLeft: 0xa0,
    ShiftRight: 0xa1,
    ControlLeft: 0xa2,
    ControlRight: 0xa3,
    AltLeft: 0xa4,
    AltRight: 0xa5,
    MetaLeft: 0x5b,
    MetaRight: 0x5c,
  };
  if (event.code in sided) return sided[event.code];
  const vk = event.keyCode;
  return vk > 0 && vk < 0xff ? vk : null;
}

/** 0.4 -> "0.4 ms", 80 -> "80 ms", 1500 -> "1.5 s", 83_000 -> "1:23" */
export function formatMs(ms: number): string {
  const safe = Math.max(0, ms);
  if (safe < 10) return `${Number(safe.toFixed(1))} ms`;
  if (safe < 1000) return `${Math.round(safe)} ms`;
  if (safe < 60_000) return `${Number((safe / 1000).toFixed(2))} s`;
  const minutes = Math.floor(safe / 60_000);
  const seconds = Math.round((safe % 60_000) / 1000);
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

export function describeStep(step: Step): string {
  switch (step.type) {
    case "move":
      if (step.relative) {
        return `Camera move · ${step.dx >= 0 ? "+" : ""}${step.dx}, ${step.dy >= 0 ? "+" : ""}${step.dy}`;
      }
      if (step.from && step.to) {
        return `Mouse move · (${step.from[0]}, ${step.from[1]}) → (${step.to[0]}, ${step.to[1]})`;
      }
      return "Mouse move";
    case "key":
      return keyName(step.vk);
    case "button":
      return (
        MOUSE_BUTTONS.find((b) => b.value === step.button)?.label ?? "Click"
      );
    case "wheel": {
      const notches = Math.abs(step.delta) / WHEEL_NOTCH;
      const dir = step.horizontal
        ? step.delta > 0
          ? "right"
          : "left"
        : step.delta > 0
          ? "up"
          : "down";
      return `Scroll ${dir} × ${Number(notches.toFixed(2))}`;
    }
  }
}

/** How long a step lasts, not counting its delay. */
export function stepLengthMs(step: Step): number {
  if (step.type === "move") return step.durationMs;
  if (
    (step.type === "key" || step.type === "button") &&
    step.action === "press"
  )
    return step.holdMs;
  return 0;
}

export function totalMs(draft: MacroDraft): number {
  return (
    draft.steps.reduce((sum, s) => sum + s.delayMs + stepLengthMs(s), 0) +
    draft.endDelayMs
  );
}

/** Raw input events the draft replays (a press counts twice). */
export function eventCount(draft: MacroDraft): number {
  return draft.steps.reduce((sum, s) => {
    if (s.type === "move") return sum + s.count;
    if (s.type === "wheel") return sum + 1;
    return sum + (s.action === "press" ? 2 : 1);
  }, 0);
}

export type NewStepKind = "key" | "click" | "wheel";

export function newStep(kind: NewStepKind): EditStep {
  switch (kind) {
    case "key":
      return {
        type: "key",
        vk: 0x41,
        scan: 0,
        extended: false,
        action: "press",
        holdMs: 50,
        delayMs: 100,
      };
    case "click":
      return {
        type: "button",
        button: "left",
        action: "press",
        holdMs: 50,
        delayMs: 100,
      };
    case "wheel":
      return {
        type: "wheel",
        delta: -WHEEL_NOTCH,
        horizontal: false,
        delayMs: 100,
      };
  }
}

export function clampMs(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(STEP_MS_MAX, Math.max(0, value));
}

/** Immutable helpers for the editor's list. */
export function replaceStep(
  steps: EditStep[],
  index: number,
  next: EditStep,
): EditStep[] {
  return steps.map((s, i) => (i === index ? next : s));
}

export function removeStep(steps: EditStep[], index: number): EditStep[] {
  return steps.filter((_, i) => i !== index);
}

export function insertStep(
  steps: EditStep[],
  index: number,
  step: EditStep,
): EditStep[] {
  return [...steps.slice(0, index), step, ...steps.slice(index)];
}

export function moveStep(
  steps: EditStep[],
  index: number,
  offset: -1 | 1,
): EditStep[] {
  const target = index + offset;
  if (target < 0 || target >= steps.length) return steps;
  const next = [...steps];
  [next[index], next[target]] = [next[target], next[index]];
  return next;
}

/**
 * Moves the step at `from` to the insertion point `to` (0 = first,
 * steps.length = last), as a drag and drop does.
 */
export function moveStepTo(
  steps: EditStep[],
  from: number,
  to: number,
): EditStep[] {
  if (from < 0 || from >= steps.length) return steps;
  const target = Math.max(0, Math.min(steps.length, to));
  if (target === from || target === from + 1) return steps;
  const next = [...steps];
  const [moved] = next.splice(from, 1);
  next.splice(target > from ? target - 1 : target, 0, moved);
  return next;
}
