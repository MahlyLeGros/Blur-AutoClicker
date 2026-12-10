import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { describeEntry, type LibraryEntry } from "../../../macroModel";
import { PencilIcon, TrashIcon } from "./MacroIcons";

interface Props {
  entries: LibraryEntry[];
  currentId: string | null;
  disabled: boolean;
  emptyHint: string;
  onSelect: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onDelete: (id: string) => void;
  onEdit: (entry: LibraryEntry) => void;
}

/** Saved macros: click to load, double-click the name to rename. */
export default function MacroLibrary({
  entries,
  currentId,
  disabled,
  emptyHint,
  onSelect,
  onRename,
  onDelete,
  onEdit,
}: Props) {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const inputRef = useRef<HTMLInputElement | null>(null);
  const activeRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (editing) inputRef.current?.select();
  }, [editing]);

  // Keep the loaded macro in view, for example right after a recording.
  useEffect(() => {
    activeRef.current?.scrollIntoView({ block: "nearest" });
  }, [currentId, entries]);

  const commit = (entry: LibraryEntry) => {
    const name = draft.trim();
    setEditing(null);
    if (name && name !== entry.name) onRename(entry.id, name);
  };

  const onKey = (
    event: KeyboardEvent<HTMLInputElement>,
    entry: LibraryEntry,
  ) => {
    if (event.key === "Enter") commit(entry);
    if (event.key === "Escape") setEditing(null);
  };

  if (entries.length === 0) {
    return (
      <div className="macro-library-shell">
        <div className="macro-library macro-library--empty">{emptyHint}</div>
      </div>
    );
  }

  return (
    <div className="macro-library-shell">
      <div className="macro-library" role="listbox" aria-label="Saved macros">
        {entries.map((entry) => {
          const active = entry.id === currentId;
          return (
            <div
              key={entry.id}
              ref={active ? activeRef : undefined}
              role="option"
              aria-selected={active}
              aria-disabled={disabled}
              tabIndex={disabled ? -1 : 0}
              className={`macro-library-item ${active ? "active" : ""}`}
              onClick={() => !disabled && !active && onSelect(entry.id)}
              onKeyDown={(event) => {
                if (
                  event.key === "Enter" &&
                  !disabled &&
                  editing !== entry.id
                ) {
                  onSelect(entry.id);
                }
              }}
            >
              {editing === entry.id ? (
                <input
                  ref={inputRef}
                  className="macro-library-input"
                  value={draft}
                  maxLength={40}
                  onChange={(event) => setDraft(event.target.value)}
                  onBlur={() => commit(entry)}
                  onKeyDown={(event) => onKey(event, entry)}
                  onClick={(event) => event.stopPropagation()}
                />
              ) : (
                <span
                  className="macro-library-name"
                  title="Double-click to rename"
                  onDoubleClick={(event) => {
                    event.stopPropagation();
                    setDraft(entry.name);
                    setEditing(entry.id);
                  }}
                >
                  {entry.name}
                </span>
              )}
              <span className="macro-library-meta">{describeEntry(entry)}</span>
              <button
                type="button"
                className="macro-library-delete macro-library-edit"
                title="Edit the steps and delays"
                aria-label={`Edit ${entry.name}`}
                onClick={(event) => {
                  event.stopPropagation();
                  onEdit(entry);
                }}
              >
                <PencilIcon size={14} />
              </button>
              <button
                type="button"
                className="macro-library-delete"
                title="Delete this macro"
                aria-label={`Delete ${entry.name}`}
                disabled={disabled && active}
                onClick={(event) => {
                  event.stopPropagation();
                  onDelete(entry.id);
                }}
              >
                <TrashIcon />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
