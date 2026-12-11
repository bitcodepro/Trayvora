import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

type ImportReport = {
  imported: string[];
  warnings: string[];
};

export default function LegacyPreferencesImport() {
  const [busy, setBusy] = useState(false);
  const [report, setReport] = useState<ImportReport>();
  const [error, setError] = useState("");

  async function chooseAndImport() {
    setBusy(true);
    setError("");
    setReport(undefined);
    try {
      const directory = await open({ directory: true, multiple: false });
      if (typeof directory !== "string") return;
      const result = await invoke<ImportReport>("import_legacy_preferences", {
        directory,
      });
      setReport(result);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="settings-import">
      <h3>Import from Trayvora Classic</h3>
      <p className="subtle">
        Choose the old settings folder to import appearance, recognition,
        playback, voice shortcuts, templates, routing phrases, discussion
        settings, interface language, MCP appearance access, the deep question
        history, the shared Explorer folders, the request history and the
        linked Codex Desktop and Claude chats. The imported fields update this
        profile. Set an OpenAI API key in this installation if needed.
      </p>
      <button type="button" disabled={busy} onClick={() => void chooseAndImport()}>
        {busy ? "Importing settings…" : "Import legacy settings…"}
      </button>
      {report && (
        <div role="status">
          <p>Imported {report.imported.join(", ")}.</p>
          {report.warnings.length > 0 && (
            <ul>
              {report.warnings.map((warning) => (
                <li key={warning}>{warning}</li>
              ))}
            </ul>
          )}
        </div>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
