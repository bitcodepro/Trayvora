import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./voice-capture-settings.css";
import WhisperModelManager from "./WhisperModelManager";

type Backend = null | "whisper" | "open-ai";
export interface VoiceCapturePreferences {
  microphone: string | null;
  language: string;
  hints: string;
  whisperModel: string;
  sessionBackend: Backend;
  questionBackend: Backend;
  systemBackend: Backend;
}
type Microphone = { id: string; name: string; isDefault: boolean };

export default function VoiceCaptureSettings() {
  const [settings, setSettings] = useState<VoiceCapturePreferences | null>(
    null,
  );
  const [devices, setDevices] = useState<Microphone[]>([]);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const state = useRef<VoiceCapturePreferences | null>(null);
  const sequence = useRef(Promise.resolve());
  const revision = useRef(0);
  const mounted = useRef(true);

  async function refreshDevices() {
    try {
      const microphones = await invoke<Microphone[]>("list_microphones");
      if (mounted.current) setDevices(microphones);
    } catch (reason) {
      if (mounted.current) setError(String(reason));
    }
  }

  useEffect(() => {
    mounted.current = true;
    void invoke<VoiceCapturePreferences>("get_voice_capture_settings")
      .then((value) => {
        if (!mounted.current) return;
        state.current = value;
        setSettings(value);
      })
      .catch((reason) => {
        if (mounted.current) setError(String(reason));
      });
    void refreshDevices();
    const power = listen<boolean>("power-audio-state", ({ payload }) => {
      if (!payload) void refreshDevices();
    });
    return () => {
      mounted.current = false;
      void power.then((off) => off());
    };
  }, []);

  function save(patch: Partial<VoiceCapturePreferences>) {
    if (!state.current) return;
    const currentRevision = ++revision.current;
    state.current = { ...state.current, ...patch };
    setSettings(state.current);
    setError("");
    setStatus("Saving…");
    // Serialize updates so a delayed hint save cannot replace a newer microphone selection.
    const candidate = state.current;
    sequence.current = sequence.current.then(async () => {
      try {
        const result = await invoke<VoiceCapturePreferences>(
          "save_voice_capture_settings",
          { settings: candidate },
        );
        if (mounted.current && revision.current === currentRevision) {
          state.current = result;
          setSettings(result);
          setStatus("Saved automatically.");
        }
      } catch (reason) {
        if (mounted.current) {
          setError(String(reason));
          setStatus("");
        }
      }
    });
  }

  if (!settings)
    return (
      <section
        className="voice-capture-settings"
        aria-label="Voice capture settings"
      >
        {error ? (
          <p role="alert">{error}</p>
        ) : (
          <p role="status">Loading voice settings…</p>
        )}
      </section>
    );

  const unavailable =
    settings.microphone !== null &&
    !devices.some(
      (device) =>
        device.id === settings.microphone ||
        device.name === settings.microphone,
    );
  // Settings saved by older versions hold a device name; show it as that device until re-selected.
  const selectedMicrophone =
    devices.find(
      (device) =>
        device.id === settings.microphone ||
        device.name === settings.microphone,
    )?.id ??
    settings.microphone ??
    "";
  const backends: {
    key: "sessionBackend" | "questionBackend" | "systemBackend";
    label: string;
    hint: string;
  }[] = [
    {
      key: "sessionBackend",
      label: "Agent chat dictation",
      hint: "Recognizer used when dictating messages to Codex or Claude.",
    },
    {
      key: "questionBackend",
      label: "Quick and deep questions",
      hint: "Recognizer used for voice questions in short- and long-memory modes.",
    },
    {
      key: "systemBackend",
      label: "System audio",
      hint: "Recognizer used for captured computer audio. By default OpenAI is used when an API key is saved. Microphone selection does not change this source.",
    },
  ];
  return (
    <section
      className="voice-capture-settings"
      aria-label="Voice capture settings"
    >
      <h3>Voice capture</h3>
      <label>
        Microphone
        <select
          value={selectedMicrophone}
          onChange={(event) => save({ microphone: event.target.value || null })}
        >
          <option value="">Windows default microphone</option>
          {unavailable && (
            <option value={settings.microphone!}>
              {settings.microphone!.startsWith("{")
                ? "Saved microphone"
                : settings.microphone}{" "}
              — unavailable
            </option>
          )}
          {devices.map((device) => (
            <option key={device.id} value={device.id}>
              {device.name}
              {device.isDefault ? " (current default)" : ""}
            </option>
          ))}
        </select>
      </label>
      {unavailable && (
        <p className="subtle">
          The saved microphone is currently unavailable. Connect it or select
          another input.
        </p>
      )}
      <button type="button" onClick={() => void refreshDevices()}>
        Refresh microphones
      </button>
      <label>
        Transcription language
        <select
          value={settings.language}
          onChange={(event) => save({ language: event.target.value })}
        >
          <option value="auto">Auto detect</option>
          <option value="ru">Russian</option>
          <option value="uk">Ukrainian</option>
          <option value="en">English</option>
        </select>
      </label>
      <WhisperModelManager
        selectedId={settings.whisperModel}
        onSelect={(id) => save({ whisperModel: id })}
      />
      <label>
        Transcription hints
        <textarea
          value={settings.hints}
          maxLength={16000}
          placeholder="Codex, MCP, repository names…"
          onChange={(event) => {
            const next = { ...settings, hints: event.target.value };
            state.current = next;
            setSettings(next);
          }}
          onBlur={(event) => save({ hints: event.target.value })}
        />
      </label>
      <p className="subtle">
        Names, technical terms and spelling hints. Saved when you leave the
        field.
      </p>
      <h3>Recognizer by mode</h3>
      {backends.map((area) => (
        <label key={area.key} title={area.hint}>
          {area.label}
          <select
            aria-description={area.hint}
            value={settings[area.key] ?? ""}
            onChange={(event) =>
              save({ [area.key]: (event.target.value || null) as Backend })
            }
          >
            <option value="">Use default recognizer</option>
            <option value="whisper">Local Whisper</option>
            <option value="open-ai">OpenAI Audio API</option>
          </select>
        </label>
      ))}
      {error && (
        <div role="alert" className="error">
          {error}
        </div>
      )}
      <p role="status" className="subtle">
        {status}
      </p>
    </section>
  );
}
