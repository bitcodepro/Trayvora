import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { X } from "lucide-react";

const labels = {
  started: "Trayvora started",
  windowsSuspended: "Windows suspended",
  windowsResumed: "Windows resumed",
  voiceActionFailed: "Voice shortcut or recording failed",
  audioExportFailed: "Audio export failed",
  audioExported: "Audio exported",
  codexCompleted: "Codex replied",
  codexFailed: "Codex request failed or delivery was unconfirmed",
  claudeCompleted: "Claude replied",
  claudeFailed: "Claude request failed or delivery was unconfirmed",
  replyPersistenceFailed: "Failed to save the agent reply",
};

type Entry = { timestamp: number; event: keyof typeof labels };

export default function DiagnosticsDialog({ close }: { close: () => void }) {
  const [errorsOnly, setErrorsOnly] = useState(false);
  const [revision, setRevision] = useState(0);
  const [rows, setRows] = useState<Entry[]>([]);
  const [status, setStatus] = useState("Loading events…");

  useEffect(() => {
    let active = true;
    invoke<Entry[]>("app_diagnostics", { errorsOnly }).then(
      (entries) => {
        if (!active) return;
        setRows(entries);
        setStatus(entries.length ? "" : "No events to show.");
      },
      (error) => {
        if (active) setStatus(String(error));
      },
    );
    return () => { active = false; };
  }, [errorsOnly, revision]);

  return (
    <div className="modal-backdrop" onKeyDown={(event) => { if (event.key === "Escape") close(); }}>
      <section className="modal" role="dialog" aria-modal="true" aria-label="Diagnostics">
        <div className="bar">
          <h2>Diagnostics</h2>
          <div className="spacer" />
          <button aria-label="Close diagnostics" onClick={close} autoFocus><X size={16} /></button>
        </div>
        <div className="bar">
          <label><input type="checkbox" checked={errorsOnly} onChange={(event) => {
            setRows([]);
            setStatus("Loading events…");
            setErrorsOnly(event.target.checked);
          }} /> Errors only</label>
          <button onClick={() => setRevision((value) => value + 1)}>Refresh</button>
        </div>
        <p className="subtle">Local activity from the last seven days.</p>
        {status && <p role="status">{status}</p>}
        <ul>
          {rows.map((entry, index) => (
            <li key={entry.timestamp + "-" + index}>
              <time className="subtle">{new Date(entry.timestamp * 1000).toLocaleString()}</time>
              {" · "}{labels[entry.event]}
            </li>
          ))}
        </ul>
      </section>
    </div>
  );
}