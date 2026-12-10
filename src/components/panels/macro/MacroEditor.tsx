import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { logDiagnostic } from "../../../diagnostics";
import {
  MOUSE_BUTTONS,
  PRESS_ACTIONS,
  WHEEL_NOTCH,
  WHEEL_NOTCHES_MAX,
  clampMs,
  describeStep,
  eventCount,
  formatMs,
  insertStep,
  keyName,
  moveStep,
  moveStepTo,
  newStep,
  removeStep,
  replaceStep,
  totalMs,
  vkFromKeyEvent,
  type EditStep,
  type MacroDraft,
  type NewStepKind,
  type PressAction,
} from "../../../macroEdit";
import type { MacroStatus } from "../../../macroModel";
import {
  ArrowLeftIcon,
  GripIcon,
  GamepadIcon,
  KeyboardIcon,
  MouseIcon,
  MoveIcon,
  PlusIcon,
  ScrollWheelIcon,
  TimerIcon,
  TrashIcon,
} from "./MacroIcons";

interface Props {
  id: string;
  name: string;
  onClose: () => void;
  onSaved: (status: MacroStatus) => void;
}

function errorText(err: unknown): string {
  return typeof err === "string" ? err : String(err);
}

/** Number field that commits on Enter or blur, so typing is never fought. */
function NumberField({
  value,
  onChange,
  min = 0,
  max,
  step = 1,
  suffix,
  title,
  wide,
}: {
  value: number;
  onChange: (next: number) => void;
  min?: number;
  max: number;
  step?: number;
  suffix: string;
  title: string;
  wide?: boolean;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? String(Number(value.toFixed(1)));
  const commit = () => {
    if (draft === null) return;
    const parsed = Number(draft.replace(",", "."));
    setDraft(null);
    if (Number.isFinite(parsed)) {
      onChange(Math.min(max, Math.max(min, Math.round(parsed / step) * step)));
    }
  };
  return (
    <label
      className={`macro-ed-field ${wide ? "macro-ed-field--wide" : ""}`}
      title={title}
    >
      <input
        inputMode="decimal"
        value={shown}
        aria-label={title}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") event.currentTarget.blur();
          if (event.key === "Escape") setDraft(null);
        }}
      />
      <span>{suffix}</span>
    </label>
  );
}

function Select<T extends string>({
  value,
  options,
  onChange,
  title,
}: {
  value: T;
  options: readonly { value: T; label: string }[];
  onChange: (next: T) => void;
  title: string;
}) {
  return (
    <select
      className="macro-ed-select"
      value={value}
      title={title}
      aria-label={title}
      onChange={(event) => onChange(event.target.value as T)}
    >
      {options.map((o) => (
        <option key={o.value} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
  );
}

function stepIcon(step: EditStep): ReactNode {
  switch (step.type) {
    case "move":
      return step.relative ? <GamepadIcon /> : <MoveIcon />;
    case "key":
      return <KeyboardIcon />;
    case "button":
      return <MouseIcon />;
    case "wheel":
      return <ScrollWheelIcon />;
  }
}

const ADD_OPTIONS: readonly { kind: NewStepKind; label: string }[] = [
  { kind: "key", label: "Key" },
  { kind: "click", label: "Click" },
  { kind: "wheel", label: "Scroll" },
];

const WHEEL_DIRS = [
  { value: "down", label: "Scroll down" },
  { value: "up", label: "Scroll up" },
  { value: "left", label: "Scroll left" },
  { value: "right", label: "Scroll right" },
] as const;
type WheelDir = (typeof WHEEL_DIRS)[number]["value"];

/** Edit the delays and actions of a saved macro. */
export default function MacroEditor({ id, name, onClose, onSaved }: Props) {
  const [draft, setDraft] = useState<MacroDraft | null>(null);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [selected, setSelected] = useState<number | null>(null);
  const [capturing, setCapturing] = useState<number | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const listRef = useRef<HTMLDivElement | null>(null);

  const load = useCallback(async () => {
    try {
      setDraft(await invoke<MacroDraft>("macro_edit_open", { id }));
      setDirty(false);
      setError(null);
    } catch (err) {
      setError(errorText(err));
    }
  }, [id]);

  useEffect(() => {
    let disposed = false;
    invoke<MacroDraft>("macro_edit_open", { id })
      .then((d) => !disposed && setDraft(d))
      .catch((err) => !disposed && setError(errorText(err)));
    return () => {
      disposed = true;
    };
  }, [id]);

  const update = useCallback((next: (d: MacroDraft) => MacroDraft) => {
    setDraft((d) => (d ? next(d) : d));
    setDirty(true);
    setConfirmDiscard(false);
  }, []);

  const setStep = (index: number, patch: Partial<EditStep>) =>
    update((d) => ({
      ...d,
      steps: replaceStep(d.steps, index, {
        ...d.steps[index],
        ...patch,
      } as EditStep),
    }));

  // Key capture: the next key pressed becomes the step's key. The app's
  // hotkeys are paused meanwhile, so F9/F10 can be picked too.
  useEffect(() => {
    if (capturing === null) return;
    void invoke("set_hotkey_capture_active", { active: true }).catch(() => {});
    const onKey = (event: globalThis.KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      const vk = vkFromKeyEvent(event);
      if (vk !== null) {
        setStep(capturing, { vk, scan: 0, extended: false });
      }
      setCapturing(null);
    };
    const cancel = () => setCapturing(null);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("mousedown", cancel, true);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("mousedown", cancel, true);
      window.removeEventListener("blur", cancel);
      void invoke("set_hotkey_capture_active", { active: false }).catch(
        () => {},
      );
    };
    // setStep only depends on update, which is stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [capturing]);

  // Drag and drop: the grip lifts the row, which then follows the pointer
  // while the other rows slide aside to show where it will land.
  const [drag, setDrag] = useState<{
    from: number;
    final: number;
    dy: number;
    pitch: number;
  } | null>(null);
  const dragRef = useRef<{
    from: number;
    final: number;
    y: number;
    startY: number;
    startScroll: number;
    pitch: number;
    centers: number[];
  } | null>(null);

  const startDrag = (event: ReactPointerEvent<HTMLElement>, index: number) => {
    const list = listRef.current;
    if (event.button !== 0 || !list) return;
    event.preventDefault();
    event.stopPropagation();
    setSelected(index);
    const rows = [...list.querySelectorAll<HTMLElement>("[data-index]")];
    // Layout before anything moves: row centers in list content coordinates.
    const centers = rows.map((r) => r.offsetTop + r.offsetHeight / 2);
    const pitch =
      rows.length > 1
        ? rows[1].offsetTop - rows[0].offsetTop
        : rows[index].offsetHeight;
    const state = {
      from: index,
      final: index,
      y: event.clientY,
      startY: event.clientY,
      startScroll: list.scrollTop,
      pitch,
      centers,
    };
    dragRef.current = state;

    const refresh = () => {
      const current = dragRef.current;
      const el = listRef.current;
      if (!current || !el) return;
      const dy =
        current.y - current.startY + (el.scrollTop - current.startScroll);
      const center = current.centers[current.from] + dy;
      let final = 0;
      current.centers.forEach((c, i) => {
        if (i !== current.from && c < center) final += 1;
      });
      current.final = final;
      setDrag({ from: current.from, final, dy, pitch: current.pitch });
    };
    refresh();

    let frame = 0;
    // Scroll the list while the pointer is near its top or bottom edge.
    const autoScroll = () => {
      const el = listRef.current;
      const current = dragRef.current;
      if (!el || !current) return;
      const rect = el.getBoundingClientRect();
      const edge = 28;
      let delta = 0;
      if (current.y < rect.top + edge)
        delta = -Math.ceil((rect.top + edge - current.y) / 3);
      if (current.y > rect.bottom - edge)
        delta = Math.ceil((current.y - rect.bottom + edge) / 3);
      if (delta) {
        const before = el.scrollTop;
        el.scrollTop += delta;
        if (el.scrollTop !== before) refresh();
      }
      frame = requestAnimationFrame(autoScroll);
    };
    frame = requestAnimationFrame(autoScroll);

    const onMove = (e: PointerEvent) => {
      if (!dragRef.current) return;
      dragRef.current.y = e.clientY;
      refresh();
    };
    const finish = (commit: boolean) => {
      cancelAnimationFrame(frame);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("keydown", onKey, true);
      const current = dragRef.current;
      dragRef.current = null;
      setDrag(null);
      if (!commit || !current || current.final === current.from) return;
      const { from, final } = current;
      update((d) => ({
        ...d,
        steps: moveStepTo(d.steps, from, final > from ? final + 1 : final),
      }));
      setSelected(final);
    };
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        finish(false);
      }
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("keydown", onKey, true);
  };

  /** Where a row is drawn during a drag. */
  const dragOffset = (index: number): number => {
    if (!drag) return 0;
    if (index === drag.from) return drag.dy;
    if (drag.final > drag.from && index > drag.from && index <= drag.final)
      return -drag.pitch;
    if (drag.final < drag.from && index >= drag.final && index < drag.from)
      return drag.pitch;
    return 0;
  };

  const add = (kind: NewStepKind) => {
    if (!draft) return;
    const at = selected === null ? draft.steps.length : selected + 1;
    update((d) => ({ ...d, steps: insertStep(d.steps, at, newStep(kind)) }));
    setSelected(at);
    requestAnimationFrame(() => {
      listRef.current
        ?.querySelector(`[data-index="${at}"]`)
        ?.scrollIntoView({ block: "nearest" });
    });
  };

  const save = async () => {
    if (!draft) return;
    setSaving(true);
    try {
      const status = await invoke<MacroStatus>("macro_edit_save", {
        id,
        draft,
      });
      onSaved(status);
      await load();
    } catch (err) {
      const text = errorText(err);
      setError(text);
      logDiagnostic("MacroEditor.save", { error: text });
    } finally {
      setSaving(false);
    }
  };

  const close = () => {
    if (dirty && !confirmDiscard) {
      setConfirmDiscard(true);
      return;
    }
    onClose();
  };

  const summary = draft
    ? `${draft.steps.length.toLocaleString()} steps · ${eventCount(draft).toLocaleString()} events · ${formatMs(totalMs(draft))}`
    : "";

  return (
    <div className="adv-panel adv-panel-text macro-panel macro-editor">
      <div className="adv-sectioncontainer macro-ed-card">
        <div className="macro-ed-header">
          <button
            type="button"
            className="macro-icon-btn macro-ed-back"
            title="Back to the Macro tab"
            aria-label="Back"
            onClick={close}
          >
            <ArrowLeftIcon />
          </button>
          <div className="macro-ed-title">
            <span className="adv-card-title">Edit · {draft?.name ?? name}</span>
            <span className="macro-ed-summary">{summary}</span>
          </div>
          <div className="macro-ed-add" role="group" aria-label="Add a step">
            <PlusIcon size={14} />
            {ADD_OPTIONS.map((o) => (
              <button
                key={o.kind}
                type="button"
                className="macro-ed-chip"
                title={
                  selected === null
                    ? `Add a ${o.label.toLowerCase()} at the end`
                    : `Add a ${o.label.toLowerCase()} after step ${selected + 1}`
                }
                disabled={!draft}
                onClick={() => add(o.kind)}
              >
                {o.label}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="macro-btn macro-ed-action"
            onClick={close}
          >
            {confirmDiscard ? "Discard changes?" : dirty ? "Cancel" : "Close"}
          </button>
          <button
            type="button"
            className="macro-btn macro-btn--play macro-ed-action"
            disabled={!dirty || saving || !draft}
            onClick={() => void save()}
          >
            {saving ? "Saving…" : "Save"}
          </button>
        </div>
        {error && (
          <div
            className="macro-note macro-ed-error"
            role="status"
            title={error}
          >
            {error}
          </div>
        )}
        <div className="macro-ed-shell">
          <div className="macro-ed-list" ref={listRef}>
            {!draft && !error && <div className="macro-ed-empty">Loading…</div>}
            {draft?.steps.map((step, index) => (
              <div
                key={index}
                data-index={index}
                className={[
                  "macro-ed-row",
                  selected === index ? "selected" : "",
                  drag ? "sorting" : "",
                  drag?.from === index ? "lifted" : "",
                ].join(" ")}
                style={
                  drag
                    ? {
                        transform: `translateY(${dragOffset(index)}px)${drag.from === index ? " scale(1.015)" : ""}`,
                      }
                    : undefined
                }
                onClick={() => setSelected(index)}
              >
                <span
                  className="macro-ed-grip"
                  role="button"
                  tabIndex={0}
                  title="Drag to move this step (or Alt+Up/Down)"
                  aria-label={`Move step ${index + 1}`}
                  onPointerDown={(event) => startDrag(event, index)}
                  onKeyDown={(event) => {
                    const offset =
                      event.key === "ArrowUp"
                        ? -1
                        : event.key === "ArrowDown"
                          ? 1
                          : 0;
                    if (!offset || !event.altKey) return;
                    event.preventDefault();
                    const target = index + offset;
                    if (target < 0 || target >= draft.steps.length) return;
                    update((d) => ({
                      ...d,
                      steps: moveStep(d.steps, index, offset as -1 | 1),
                    }));
                    setSelected(target);
                    requestAnimationFrame(() =>
                      (
                        listRef.current?.querySelector(
                          `[data-index="${target}"] .macro-ed-grip`,
                        ) as HTMLElement | null
                      )?.focus(),
                    );
                  }}
                >
                  <GripIcon />
                </span>
                <span className="macro-ed-index">{index + 1}</span>
                <span className="macro-ed-wait" title="Wait before this step">
                  <TimerIcon />
                  <NumberField
                    value={step.delayMs}
                    max={3_600_000}
                    step={0.1}
                    suffix="ms"
                    title="Wait before this step (ms)"
                    onChange={(v) => setStep(index, { delayMs: clampMs(v) })}
                  />
                </span>
                <span className="macro-ed-icon">{stepIcon(step)}</span>
                <div className="macro-ed-body">
                  {step.type === "move" && (
                    <>
                      <span
                        className="macro-ed-desc"
                        title={describeStep(step)}
                      >
                        {describeStep(step)}
                      </span>
                      <span className="macro-ed-meta">
                        {step.count.toLocaleString()} points
                      </span>
                      {step.count > 1 && (
                        <NumberField
                          value={step.durationMs}
                          max={3_600_000}
                          step={0.1}
                          suffix="ms"
                          title="How long this mouse move lasts (ms)"
                          wide
                          onChange={(v) =>
                            setStep(index, { durationMs: clampMs(v) })
                          }
                        />
                      )}
                    </>
                  )}
                  {step.type === "key" && (
                    <>
                      <button
                        type="button"
                        className={`macro-ed-key ${capturing === index ? "capturing" : ""}`}
                        title="Click, then press the key to use"
                        onClick={(event) => {
                          event.stopPropagation();
                          setSelected(index);
                          setCapturing(index);
                        }}
                        onMouseDown={(event) => event.stopPropagation()}
                      >
                        {capturing === index
                          ? "Press a key…"
                          : keyName(step.vk)}
                      </button>
                      <Select<PressAction>
                        value={step.action}
                        options={PRESS_ACTIONS}
                        title="What the key does"
                        onChange={(action) => setStep(index, { action })}
                      />
                    </>
                  )}
                  {step.type === "button" && (
                    <>
                      <Select
                        value={step.button}
                        options={MOUSE_BUTTONS}
                        title="Mouse button"
                        onChange={(button) => setStep(index, { button })}
                      />
                      <Select<PressAction>
                        value={step.action}
                        options={PRESS_ACTIONS}
                        title="What the button does"
                        onChange={(action) => setStep(index, { action })}
                      />
                    </>
                  )}
                  {(step.type === "key" || step.type === "button") &&
                    step.action === "press" && (
                      <NumberField
                        value={step.holdMs}
                        max={3_600_000}
                        step={0.1}
                        suffix="ms held"
                        title="How long it is held down (ms)"
                        wide
                        onChange={(v) => setStep(index, { holdMs: clampMs(v) })}
                      />
                    )}
                  {step.type === "wheel" && (
                    <>
                      <Select<WheelDir>
                        value={
                          step.horizontal
                            ? step.delta > 0
                              ? "right"
                              : "left"
                            : step.delta > 0
                              ? "up"
                              : "down"
                        }
                        options={WHEEL_DIRS}
                        title="Scroll direction"
                        onChange={(dir) => {
                          const size = Math.abs(step.delta) || WHEEL_NOTCH;
                          setStep(index, {
                            horizontal: dir === "left" || dir === "right",
                            delta:
                              dir === "up" || dir === "right" ? size : -size,
                          });
                        }}
                      />
                      <NumberField
                        value={Math.abs(step.delta) / WHEEL_NOTCH}
                        min={0.1}
                        max={WHEEL_NOTCHES_MAX}
                        step={0.1}
                        suffix="notches"
                        title="How far it scrolls (1 notch = one wheel click)"
                        wide
                        onChange={(v) =>
                          setStep(index, {
                            delta:
                              Math.sign(step.delta || -1) *
                              Math.max(1, Math.round(v * WHEEL_NOTCH)),
                          })
                        }
                      />
                    </>
                  )}
                </div>
                <div className="macro-ed-tools">
                  <button
                    type="button"
                    className="macro-ed-remove"
                    title="Remove this step"
                    aria-label="Remove this step"
                    onClick={(event) => {
                      event.stopPropagation();
                      update((d) => ({
                        ...d,
                        steps: removeStep(d.steps, index),
                      }));
                      setSelected(null);
                    }}
                  >
                    <TrashIcon />
                  </button>
                </div>
              </div>
            ))}
            {draft && (
              <div className="macro-ed-row macro-ed-row--end">
                <span className="macro-ed-grip macro-ed-grip--blank" />
                <span className="macro-ed-index" />
                <span
                  className="macro-ed-wait"
                  title="Wait after the last step"
                >
                  <TimerIcon />
                  <NumberField
                    value={draft.endDelayMs}
                    max={3_600_000}
                    step={0.1}
                    suffix="ms"
                    title="Wait after the last step (ms)"
                    onChange={(v) =>
                      update((d) => ({ ...d, endDelayMs: clampMs(v) }))
                    }
                  />
                </span>
                <span className="macro-ed-icon" />
                <span className="macro-ed-desc macro-ed-desc--muted">
                  End of the macro
                </span>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
