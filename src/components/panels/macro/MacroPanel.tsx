import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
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
  REPEAT_MAX,
  SPEED_MAX,
  SPEED_MIN,
  defaultMacroFileName,
  describeStatus,
  sanitizePlayback,
  type LibraryEntry,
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
import {
  FolderOpenIcon,
  GamepadIcon,
  GaugeIcon,
  KeyboardIcon,
  MacroIcon,
  MonitorIcon,
  PlayIcon,
  PlaybackIcon,
  RecordDotIcon,
  RepeatIcon,
  SaveIcon,
  ShieldIcon,
  StopIcon,
  TimerIcon,
} from "./MacroIcons";
import MacroEditor from "./MacroEditor";
import MacroLibrary from "./MacroLibrary";
import "./MacroPanel.css";

const REPEAT_OPTIONS = [
  { value: "times", label: "Times" },
  { value: "loop", label: "Loop" },
] as const;

const DESKTOP_MOVE_OPTIONS = [
  {
    value: "absolute",
    label: "Absolute",
    title: "Each run starts back where the recording started.",
  },
  {
    value: "relative",
    label: "Relative",
    title: "Each run continues from where the cursor is.",
  },
] as const;

const GAME_MOVE_OPTIONS = [
  {
    value: "absolute",
    label: "Absolute",
    title: "At the end of each run the camera turns back to where it started.",
  },
  {
    value: "relative",
    label: "Relative",
    title: "The camera continues from where it is.",
  },
] as const;

interface Props {
  /** The auto clicker's own hotkey, to flag conflicts. */
  clickerHotkey: string;
  clickerRunning: boolean;
}

function errorText(err: unknown): string {
  return typeof err === "string" ? err : String(err);
}

function CardTitle({
  icon,
  children,
  aside,
}: {
  icon: ReactNode;
  children: string;
  aside?: ReactNode;
}) {
  return (
    <div className="adv-card-header">
      <div className="macro-card-heading">
        <span className="macro-card-icon">{icon}</span>
        <span className="adv-card-title">{children}</span>
      </div>
      {aside}
    </div>
  );
}

function SegToggle<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: readonly { value: T; label: string; title?: string }[];
  onChange: (next: T) => void;
}) {
  return (
    <div className="adv-seg-group">
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          title={option.title}
          className={`adv-seg-btn ${value === option.value ? "active" : ""}`}
          onClick={() => onChange(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

export default function MacroPanel({ clickerHotkey, clickerRunning }: Props) {
  const [status, setStatus] = useState<MacroStatus>(DEFAULT_MACRO_STATUS);
  const [settings, setSettings] = useState<MacroSettings>(
    DEFAULT_MACRO_SETTINGS,
  );
  const [error, setError] = useState<string | null>(null);
  const [library, setLibrary] = useState<LibraryEntry[]>([]);
  const [editing, setEditing] = useState<LibraryEntry | null>(null);
  const recordInputRef = useRef<HotkeyCaptureInputHandle>(null);
  const playInputRef = useRef<HotkeyCaptureInputHandle>(null);
  const settingsRef = useRef(settings);

  useEffect(() => {
    settingsRef.current = settings;
  }, [settings]);

  // Reload the saved macros whenever the library changes.
  useEffect(() => {
    let disposed = false;
    invoke<LibraryEntry[]>("macro_list_library")
      .then((entries) => !disposed && setLibrary(entries))
      .catch(() => {});
    return () => {
      disposed = true;
    };
  }, [status.libraryRev]);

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

  const handleSelect = useCallback(
    async (id: string) => {
      applyStatus(await run<MacroStatus>("macro_select", { id }));
    },
    [applyStatus, run],
  );

  const handleRename = useCallback(
    async (id: string, name: string) => {
      applyStatus(await run<MacroStatus>("macro_rename", { id, name }));
    },
    [applyStatus, run],
  );

  const handleDelete = useCallback(
    async (id: string) => {
      applyStatus(await run<MacroStatus>("macro_delete", { id }));
    },
    [applyStatus, run],
  );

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
  const emptyHint = `Press ${settings.recordHotkey.toUpperCase()} to record a macro. Every recording is saved here; click one to load it.`;

  if (editing) {
    return (
      <MacroEditor
        id={editing.id}
        name={editing.name}
        onClose={() => setEditing(null)}
        onSaved={applyStatus}
      />
    );
  }

  return (
    <div className="adv-panel adv-panel-text adv-panel--grid macro-panel">
      <div className="adv-sectioncontainer macro-card">
        <CardTitle icon={<MacroIcon size={20} />}>Macro</CardTitle>
        <CardDivider />
        <div className="macro-status" data-state={status.state}>
          <span className="macro-status-dot" aria-hidden="true" />
          <span className="macro-status-text">
            {describeStatus(status, playback.repeat)}
          </span>
        </div>
        {message && (
          <div className="macro-note" role="status" title={message}>
            {message}
          </div>
        )}
        <MacroLibrary
          entries={library}
          currentId={status.currentId}
          disabled={busy}
          emptyHint={emptyHint}
          onSelect={handleSelect}
          onRename={handleRename}
          onDelete={handleDelete}
          onEdit={setEditing}
        />
        <div className="macro-actions">
          <button
            type="button"
            className={`macro-btn macro-btn--record ${recording ? "active" : ""}`}
            onClick={handleRecord}
            disabled={playing || (!recording && clickerRunning)}
          >
            {recording ? <StopIcon /> : <RecordDotIcon />}
            {recording ? "Stop" : "Record"}
          </button>
          <button
            type="button"
            className={`macro-btn macro-btn--play ${playing ? "active" : ""}`}
            onClick={handlePlay}
            disabled={
              recording || (!playing && (!status.hasMacro || clickerRunning))
            }
          >
            {playing ? <StopIcon /> : <PlayIcon />}
            {playing ? "Stop" : "Play"}
          </button>
          <button
            type="button"
            className="macro-icon-btn"
            onClick={handleSave}
            disabled={busy || !status.hasMacro}
            title="Save macro to a file"
            aria-label="Save macro"
          >
            <SaveIcon />
          </button>
          <button
            type="button"
            className="macro-icon-btn"
            onClick={handleLoad}
            disabled={busy}
            title="Open a macro file"
            aria-label="Open macro"
          >
            <FolderOpenIcon />
          </button>
        </div>
      </div>

      <div className="adv-sectioncontainer macro-card">
        <CardTitle icon={<PlaybackIcon size={20} />}>Playback</CardTitle>
        <CardDivider />
        <div className="macro-grid">
          <span className="macro-row-icon">
            <GaugeIcon />
          </span>
          <span className="macro-label">Speed</span>
          <div className="macro-inline">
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
            <span className="macro-row-icon" title="Pause between runs">
              <TimerIcon />
            </span>
            <span className="macro-label macro-label--inline">Pause</span>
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

          <span className="macro-row-icon">
            <RepeatIcon />
          </span>
          <span className="macro-label">Repeat</span>
          <div className="macro-inline">
            <SegToggle
              value={looping ? "loop" : "times"}
              options={REPEAT_OPTIONS}
              onChange={(next) =>
                updatePlayback({
                  repeat: next === "loop" ? 0 : Math.max(1, playback.repeat),
                })
              }
            />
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

          <span className="macro-row-icon">
            <MonitorIcon />
          </span>
          <span className="macro-label">Desktop</span>
          <SegToggle
            value={playback.desktopMove}
            options={DESKTOP_MOVE_OPTIONS}
            onChange={(desktopMove) => updatePlayback({ desktopMove })}
          />

          <span className="macro-row-icon">
            <GamepadIcon />
          </span>
          <span className="macro-label">3D games</span>
          <SegToggle
            value={playback.gameMove}
            options={GAME_MOVE_OPTIONS}
            onChange={(gameMove) => updatePlayback({ gameMove })}
          />
        </div>
      </div>

      <div className="adv-sectioncontainer macro-card">
        <CardTitle icon={<KeyboardIcon size={20} />}>Hotkeys</CardTitle>
        <CardDivider />
        {(
          [
            ["Record", "recordHotkey", recordInputRef, recordConflicts],
            ["Play", "playHotkey", playInputRef, playConflicts],
          ] as const
        ).map(([label, field, ref, conflicts]) => (
          <div className="adv-row macro-hotkey-row" key={field}>
            <span className="macro-label macro-label--short">{label}</span>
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
        <CardTitle
          icon={<ShieldIcon size={20} />}
          aside={
            <button
              type="button"
              className="adv-secondary-btn"
              onClick={handleOpenBlocklist}
            >
              Edit list
            </button>
          }
        >
          Anti-cheat protection
        </CardTitle>
        <CardDivider />
        <div className="adv-card-desc macro-anticheat-desc">
          Macros stay off while a game with an anti-cheat (Valorant, Fortnite,
          Apex, CS2…) runs, since automated input can get you banned. A game
          missing from the list is not guaranteed safe.
        </div>
      </div>
    </div>
  );
}
