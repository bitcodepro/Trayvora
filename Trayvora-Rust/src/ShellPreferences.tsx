import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { applyLanguage, languages, type UiLanguage } from "./i18n";

type Preferences = { uiLanguage: UiLanguage; discussionRounds: number };

export type StartupStatus = {
  enabled: boolean;
  otherInstallation: boolean;
  legacyEntry?: boolean;
};

/** Interface language and the default number of discussion rounds. */
export default function ShellPreferences() {
  const [preferences, setPreferences] = useState<Preferences | null>(null);
  const [rounds, setRounds] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    void invoke<Preferences>("get_shell_preferences").then(
      (saved) => {
        setPreferences(saved);
        setRounds(String(saved.discussionRounds));
      },
      (reason) => setError(String(reason)),
    );
  }, []);
  if (!preferences) return error ? <p role="alert">{error}</p> : null;

  async function saveLanguage(language: UiLanguage) {
    setError("");
    try {
      setPreferences(
        await invoke<Preferences>("save_ui_language", { language }),
      );
      await applyLanguage(language);
    } catch (reason) {
      setError(String(reason));
    }
  }

  async function saveRounds() {
    const value = Number(rounds);
    if (!Number.isInteger(value) || value < 1 || value > 10) {
      setError("Choose between one and ten discussion rounds.");
      return;
    }
    setError("");
    try {
      const saved = await invoke<Preferences>("save_discussion_rounds", {
        rounds: value,
      });
      setPreferences(saved);
      setRounds(String(saved.discussionRounds));
    } catch (reason) {
      setError(String(reason));
    }
  }

  return (
    <section className="shell-preferences">
      <h3>Interface</h3>
      <label>
        Interface language
        <select
          value={preferences.uiLanguage}
          onChange={(event) =>
            void saveLanguage(event.target.value as UiLanguage)
          }
        >
          {languages.map((language) => (
            <option key={language.code} value={language.code}>
              {language.name}
            </option>
          ))}
        </select>
      </label>
      <label>
        Discussion rounds
        <input
          type="number"
          min={1}
          max={10}
          value={rounds}
          onChange={(event) => setRounds(event.target.value)}
          onBlur={() => void saveRounds()}
          onKeyDown={(event) => {
            if (event.key === "Enter") void saveRounds();
          }}
        />
      </label>
      <p className="subtle">
        How many times the lead agent hands the plan to the other agent when a
        discussion does not set its own count.
      </p>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

/** Offers, as an explicit action, to remove the Trayvora Classic startup entry. */
export function LegacyStartupNotice({
  status,
  onChange,
}: {
  status: StartupStatus;
  onChange: (status: StartupStatus) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  if (!status.legacyEntry || !status.enabled) return null;
  return (
    <div className="legacy-startup" role="status">
      <p className="subtle">
        Trayvora Classic also starts with Windows. Both apps would then run
        at sign-in.
      </p>
      <button
        type="button"
        disabled={busy}
        onClick={async () => {
          setBusy(true);
          setError("");
          try {
            onChange(await invoke<StartupStatus>("remove_legacy_startup"));
          } catch (reason) {
            setError(String(reason));
          } finally {
            setBusy(false);
          }
        }}
      >
        Remove Classic startup entry
      </button>
      {error && <p role="alert">{error}</p>}
    </div>
  );
}
