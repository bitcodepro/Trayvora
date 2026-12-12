import { useId, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { Download, LoaderCircle, X } from "lucide-react";
import "./legacy-organizer-import.css";

export interface LegacyOrganizerImportResult {
  imported: string[];
  alreadyImported: string[];
  deleted: string[];
  diagnostics: string[];
  rootId: string;
}
export interface LegacyOrganizerImportProps {
  onImported: (result: LegacyOrganizerImportResult) => void | Promise<void>;
  className?: string;
}
export default function LegacyOrganizerImport({
  onImported,
  className,
}: LegacyOrganizerImportProps) {
  const [opened, setOpened] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<LegacyOrganizerImportResult | null>(
    null,
  );
  const [error, setError] = useState("");
  const [refreshError, setRefreshError] = useState("");
  const lock = useRef(false);
  const titleId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const dialog = useRef<HTMLDivElement>(null);
  const first = useRef<HTMLButtonElement>(null);
  async function choose() {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setError("");
    setRefreshError("");
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Choose the legacy Trayvora organizer directory",
      });
      if (!selected) return;
      setResult(null);
      const imported = await invoke<LegacyOrganizerImportResult>(
        "import_legacy_organizer",
        { directory: selected },
      );
      setResult(imported);
      try {
        await onImported(imported);
      } catch (reason) {
        setRefreshError(
          "Import completed, but the session list could not be refreshed: " +
            String(reason),
        );
      }
    } catch (reason) {
      setError(String(reason));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  function close() {
    if (busy) return;
    setOpened(false);
    requestAnimationFrame(() => trigger.current?.focus());
  }
  function keyboard(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key !== "Tab") return;
    const items = Array.from(
      dialog.current?.querySelectorAll<HTMLButtonElement>(
        "button:not(:disabled)",
      ) ?? [],
    );
    if (!items.length) {
      event.preventDefault();
      return;
    }
    const start = items[0],
      end = items[items.length - 1];
    if (
      event.shiftKey &&
      (document.activeElement === start ||
        !dialog.current?.contains(document.activeElement))
    ) {
      event.preventDefault();
      end.focus();
    } else if (
      !event.shiftKey &&
      (document.activeElement === end ||
        !dialog.current?.contains(document.activeElement))
    ) {
      event.preventDefault();
      start.focus();
    }
  }
  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={className}
        onClick={() => {
          setOpened(true);
          requestAnimationFrame(() => first.current?.focus());
        }}
      >
        <Download size={15} />
        Import legacy sessions…
      </button>
      {opened && (
        <div className="legacy-import-backdrop" onKeyDown={keyboard}>
          <div
            ref={dialog}
            className="legacy-import-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby={titleId}
            aria-busy={busy}
          >
            <header>
              <h2 id={titleId}>Import legacy sessions</h2>
              <button
                type="button"
                title="Close"
                aria-label="Close legacy import"
                disabled={busy}
                onClick={close}
              >
                <X size={18} />
              </button>
            </header>
            <div className="legacy-import-content">
              <p>
                Choose the organizer directory from the previous Windows version
                of Trayvora. The importer reads its saved sessions and folder
                structure and reports anything it cannot import.
              </p>
              {!result && (
                <p className="legacy-import-note">
                  Select the directory containing your legacy organizer data,
                  rather than an individual chat or attachment. Supported data
                  and import decisions are checked by Trayvora.
                </p>
              )}
              {busy && (
                <div className="legacy-import-progress" role="status">
                  <LoaderCircle size={18} />
                  <span>
                    Importing organizer data… Please keep this window open.
                  </span>
                </div>
              )}
              {error && (
                <div className="legacy-import-error" role="alert">
                  {error}
                </div>
              )}
              {result && (
                <>
                  <div
                    className="legacy-import-counts"
                    aria-label="Import results"
                  >
                    <div>
                      <strong>{result.imported.length}</strong>
                      <span>Imported</span>
                    </div>
                    <div>
                      <strong>{result.alreadyImported.length}</strong>
                      <span>Already imported</span>
                    </div>
                    <div>
                      <strong>{result.deleted.length}</strong>
                      <span>Deleted</span>
                    </div>
                    <div>
                      <strong>{result.diagnostics.length}</strong>
                      <span>Notices</span>
                    </div>
                  </div>
                  <p className="legacy-import-root">
                    Imported organizer: <span>{result.rootId}</span>
                  </p>
                  {(
                    [
                      { key: "imported", label: "Imported sessions" },
                      { key: "alreadyImported", label: "Already imported" },
                      { key: "deleted", label: "Deleted entries" },
                      { key: "diagnostics", label: "Warnings & diagnostics" },
                    ] as const
                  ).map(
                    (section) =>
                      result[section.key].length > 0 && (
                        <details
                          key={section.key}
                          open={section.key === "diagnostics"}
                          className={
                            section.key === "diagnostics"
                              ? "legacy-import-warnings"
                              : undefined
                          }
                        >
                          <summary>
                            {section.label} ({result[section.key].length})
                          </summary>
                          <ul>
                            {result[section.key].map((text, index) => (
                              <li key={index}>{text}</li>
                            ))}
                          </ul>
                        </details>
                      ),
                  )}
                </>
              )}
              {refreshError && (
                <p className="legacy-import-error" role="alert">
                  {refreshError}
                </p>
              )}
            </div>
            <footer>
              <button
                ref={first}
                type="button"
                disabled={busy}
                onClick={() => void choose()}
              >
                <Download size={15} />
                {busy
                  ? "Importing…"
                  : result
                    ? "Choose another directory…"
                    : "Choose directory…"}
              </button>
              <button type="button" disabled={busy} onClick={close}>
                {result ? "Done" : "Cancel"}
              </button>
            </footer>
          </div>
        </div>
      )}
    </>
  );
}
export { LegacyOrganizerImport };
