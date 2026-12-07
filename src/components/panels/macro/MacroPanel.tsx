import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { logDiagnostic } from "../../../diagnostics";
import { canonicalizeHotkeyForBackend } from "../../../hotkeys";
import {
  DEFAULT_MACRO_SETTINGS,
  DEFAULT_MACRO_STATUS,
  GAP_MAX_MS,
  MACRO_FILE_FILTERS,
  MACRO_STATUS_EVENT,
  MOVE_MODE_OPTIONS,
  REPEAT_MAX,
  SPEED_MAX,
  SPEED_MIN,
  defaultMacroFileName,
  describeMoveModes,
  describeStatus,
  sanitizePlayback,
  type MacroSettings,
  type MacroStatus,
  type PlaybackOptions,
} from "../../../macroModel";
import HotkeyCaptureInput, {
  type HotkeyCaptureInputHandle,
} from "../../HotkeyCaptureInput";
import { CardDivider, NumInput } from "../advanced/sections/shared";
import "../advanced/AdvancedPanel.css";
import "../advanced/sections/shared.css";
import "./MacroPanel.css";

interface Props {
  /** The auto clicker's own hotkey, to flag conflicts. */
  clickerHotkey: string;
  clickerRunning: boolean;
}

function errorText(err: unknown): string {
  return typeof err === "string" ? err : String(err);
}

function CardTitle({ children }: { children: string }) {
  return (
    <div className="adv-card-header">
      <span className="adv-card-title">{children}</span>
    </div>
  );
}

export default function MacroPanel({ clickerHotkey, clickerRunning }: Props) {
  const [status, setStatus] = useState<MacroStatus>(DEFAULT_MACRO_STATUS);
  const [settings, setSettings] = useState<MacroSettings>(
    DEFAULT_MACRO_SETTINGS,
  );
  const [error, setError] = useState<string | null>(null);
  const recordInputRef = useRef<HotkeyCaptureInputHandle>(null);
  const playInputRef = useRef<HotkeyCaptureInputHandle>(null);
  const settingsRef = useRef(settings);

  useEffect(() => {
    settingsRef.current = settings;
  }, [settings]);

  useEffect(() => {
    let disposed = false;
    invoke<MacroStatus>("macro_get_status")
      .then((s) => !disposed && setStatus(s))
      .catch(() => {});
    invoke<MacroSettings>("macro_get_settings")
      .then((s) => !disposed && setSettings(s))
      .catch(() => {});
    const unlisten = listen<MacroStatus>(MACRO_STATUS_EVENT, (event) => {
      setStatus(event.payload);
    });
    return () => {
      disposed = true;
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, []);

  const run = useCallback(async <T,>(command: string, args?: object) => {
    setError(null);
    try {
      return await invoke<T>(command, args as Record<string, unknown>);
    } catch (err) {
      const text = errorText(err);
      setError(text);
      logDiagnostic(`MacroPanel.${command}`, { error: text });
      return undefined;
    }
  }, []);

  const applyStatus = useCallback((s: MacroStatus | undefined) => {
    if (s) setStatus(s);
  }, []);

  const saveSettings = useCallback(
    async (next: MacroSettings) => {
      const previous = settingsRef.current;
      setSettings(next);
      const saved = await run<MacroSettings>("macro_set_settings", {
        settings: next,
      });
      setSettings(saved ?? previous);
    },
    [run],
  );

  const updatePlayback = useCallback(
    (patch: Partial<PlaybackOptions>) => {
      const current = settingsRef.current;
      void saveSettings({
        ...current,
        playback: sanitizePlayback({ ...current.playback, ...patch }),
      });
    },
    [saveSettings],
  );

  const setHotkey = useCallback(
    async (field: "recordHotkey" | "playHotkey", value: string) => {
      const canonical = await canonicalizeHotkeyForBackend(value);
      await saveSettings({ ...settingsRef.current, [field]: canonical });
    },
    [saveSettings],
  );

  const handleRecord = useCallback(async () => {
    const command =
      status.state === "recording"
        ? "macro_stop_recording"
        : "macro_start_recording";
    applyStatus(await run<MacroStatus>(command));
  }, [applyStatus, run, status.state]);

  const handlePlay = useCallback(async () => {
    if (status.state === "playing") {
      applyStatus(await run<MacroStatus>("macro_stop"));
      return;
    }
    applyStatus(
      await run<MacroStatus>("macro_play", {
        options: settingsRef.current.playback,
      }),
    );
  }, [applyStatus, run, status.state]);

  const handleSave = useCallback(async () => {
    const path = await save({
      defaultPath: defaultMacroFileName(),
      filters: MACRO_FILE_FILTERS,
    });
    if (!path) return;
    await run("macro_save_file", { path });
  }, [run]);

  const handleLoad = useCallback(async () => {
    const path = await open({ multiple: false, filters: MACRO_FILE_FILTERS });
    if (!path || Array.isArray(path)) return;
    applyStatus(await run<MacroStatus>("macro_load_file", { path }));
  }, [applyStatus, run]);

  const handleOpenBlocklist = useCallback(async () => {
    await run<string>("macro_open_blocklist");
  }, [run]);

  const busy = status.state !== "idle";
  const recording = status.state === "recording";
  const playing = status.state === "playing";
  const { playback } = settings;
  const looping = playback.repeat === 0;

  const norm = (h: string) => h.trim().toLowerCase();
  const recordConflicts = [
    ...(norm(settings.recordHotkey) === norm(clickerHotkey)
      ? ["Clicker hotkey"]
      : []),
    ...(norm(settings.recordHotkey) === norm(settings.playHotkey)
      ? ["Play macro"]
      : []),
  ];
  const playConflicts = [
    ...(norm(settings.playHotkey) === norm(clickerHotkey)
      ? ["Clicker hotkey"]
      : []),
    ...(norm(settings.recordHotkey) === norm(settings.playHotkey)
      ? ["Record macro"]
      : []),
  ];
  const message = error ?? status.message;

  return (
    <div className="adv-panel adv-panel-text adv-panel--grid macro-panel">
      <div className="adv-sectioncontainer macro-card">
        <CardTitle>Macro</CardTitle>
        <CardDivider />
        <div className="macro-status" data-state={status.state}>
          <span className="macro-status-dot" aria-hidden="true" />
          <span>{describeStatus(status, playback.repeat)}</span>
        </div>
        {message && (
          <div className="macro-message" role="status">
            {message}
          </div>
        )}
        <div className="adv-row macro-actions">
          <button
            type="button"
            className={`macro-btn macro-btn--record ${recording ? "active" : ""}`}
            onClick={handleRecord}
            disabled={playing || (!recording && clickerRunning)}
          >
            {recording ? "Stop recording" : "Record"}
          </button>
          <button
            type="button"
            className={`macro-btn macro-btn--play ${playing ? "active" : ""}`}
            onClick={handlePlay}
            disabled={
              recording || (!playing && (!status.hasMacro || clickerRunning))
            }
          >
            {playing ? "Stop" : "Play"}
          </button>
        </div>
        <div className="adv-row macro-actions">
          <button
            type="button"
            className="adv-secondary-btn"
            onClick={handleSave}
            disabled={busy || !status.hasMacro}
          >
            Save…
          </button>
          <button
            type="button"
            className="adv-secondary-btn"
            onClick={handleLoad}
            disabled={busy}
          >
            Open…
          </button>
        </div>
      </div>

      <div className="adv-sectioncontainer macro-card">
        <CardTitle>Playback</CardTitle>
        <CardDivider />
        <div className="adv-row macro-field-row">
          <span className="macro-label">Speed</span>
          <div className="adv-numbox-sm">
            <NumInput
              value={playback.speed}
              onChange={(speed) => updatePlayback({ speed })}
              min={SPEED_MIN}
              max={SPEED_MAX}
              allowDecimal
            />
            <span className="adv-unit">×</span>
          </div>
        </div>
        <div className="adv-row macro-field-row">
          <span className="macro-label">Repeat</span>
          <div className="adv-seg-group">
            <button
              type="button"
              className={`adv-seg-btn ${looping ? "" : "active"}`}
              onClick={() => looping && updatePlayback({ repeat: 1 })}
            >
              Times
            </button>
            <button
              type="button"
              className={`adv-seg-btn ${looping ? "active" : ""}`}
              onClick={() => updatePlayback({ repeat: 0 })}
            >
              Loop
            </button>
          </div>
          {!looping && (
            <div className="adv-numbox-sm">
              <NumInput
                value={playback.repeat}
                onChange={(repeat) =>
                  updatePlayback({ repeat: Math.max(1, repeat) })
                }
                min={1}
                max={REPEAT_MAX}
              />
              <span className="adv-unit">×</span>
            </div>
          )}
        </div>
        <div className="adv-row macro-field-row">
          <span className="macro-label">Pause between runs</span>
          <div className="adv-numbox-sm">
            <NumInput
              value={playback.repeatGapMs}
              onChange={(repeatGapMs) => updatePlayback({ repeatGapMs })}
              min={0}
              max={GAP_MAX_MS}
            />
            <span className="adv-unit">ms</span>
          </div>
        </div>
        {(
          [
            ["Mouse on desktop", "desktopMove"],
            ["Mouse in 3D games", "gameMove"],
          ] as const
        ).map(([label, field]) => (
          <div className="adv-row macro-field-row" key={field}>
            <span className="macro-label">{label}</span>
            <div className="adv-seg-group">
              {MOVE_MODE_OPTIONS.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  className={`adv-seg-btn ${playback[field] === option.value ? "active" : ""}`}
                  onClick={() => updatePlayback({ [field]: option.value })}
                >
                  {option.label}
                </button>
              ))}
            </div>
          </div>
        ))}
        <div className="adv-card-desc macro-move-desc">
          {describeMoveModes(playback.desktopMove, playback.gameMove)}
        </div>
      </div>

      <div className="adv-sectioncontainer macro-card">
        <CardTitle>Hotkeys</CardTitle>
        <CardDivider />
        <div className="adv-card-desc">
          Each hotkey starts and stops, even in games.
        </div>
        {(
          [
            ["Record", "recordHotkey", recordInputRef, recordConflicts],
            ["Play", "playHotkey", playInputRef, playConflicts],
          ] as const
        ).map(([label, field, ref, conflicts]) => (
          <div className="adv-row macro-hotkey-row" key={field}>
            <span className="macro-label">{label}</span>
            <div className="adv-textbox" style={{ flex: 1 }}>
              <HotkeyCaptureInput
                ref={ref}
                className="adv-textbox-text"
                value={settings[field]}
                onChange={(next: string) => void setHotkey(field, next)}
                style={{
                  background: "transparent",
                  border: "none",
                  outline: "none",
                  width: "100%",
                }}
                conflicts={conflicts}
                editable={false}
              />
            </div>
            <button
              type="button"
              className="adv-hotkey-edit-btn"
              onClick={() => ref.current?.startListening()}
              disabled={busy}
            >
              Edit
            </button>
          </div>
        ))}
      </div>

      <div className="adv-sectioncontainer macro-card">
        <CardTitle>Anti-cheat protection</CardTitle>
        <CardDivider />
        <div className="adv-card-desc">
          Macros stay off while a game with an anti-cheat (Valorant, Fortnite,
          Apex, CS2…) runs, since automated input can get you banned. A game
          missing from the list is not guaranteed safe.
        </div>
        <div className="adv-row">
          <button
            type="button"
            className="adv-secondary-btn"
            onClick={handleOpenBlocklist}
          >
            Edit blocked programs
          </button>
        </div>
      </div>
    </div>
  );
}
