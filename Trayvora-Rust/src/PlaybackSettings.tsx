import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Preferences = {
  outputDevice: string | null;
  volume: number;
  altWheel: boolean;
  language: "auto" | "en" | "ru" | "uk";
  windowsVoice: string | null;
};
type Output = { name: string; isDefault: boolean };
type Voice = { name: string; language: string };

export default function PlaybackSettings() {
  const [settings, setSettings] = useState<Preferences | null>(null);
  const [outputs, setOutputs] = useState<Output[]>([]);
  const [voices, setVoices] = useState<Voice[]>([]);
  const [error, setError] = useState("");
  const [wheelAvailable, setWheelAvailable] = useState(true);
  const saving = useRef(Promise.resolve());
  const revision = useRef(0);

  async function refresh() {
    try {
      const [devices, installed] = await Promise.all([
        invoke<Output[]>("list_playback_outputs"),
        invoke<Voice[]>("list_windows_speech_voices"),
      ]);
      setOutputs(devices);
      setVoices(installed);
    } catch (reason) {
      setError(String(reason));
    }
  }

  useEffect(() => {
    void invoke<Preferences>("get_playback_settings")
      .then(setSettings)
      .catch((reason) => setError(String(reason)));
    void refresh();
    void invoke<boolean>("volume_wheel_available")
      .then(setWheelAvailable)
      .catch(() => setWheelAvailable(false));
    const off = listen<Preferences>(
      "playback-settings-changed",
      ({ payload }) => setSettings(payload),
    );
    const power = listen<boolean>("power-audio-state", ({ payload }) => {
      if (!payload) void refresh();
    });
    return () => {
      void off.then((unlisten) => unlisten());
      void power.then((unlisten) => unlisten());
    };
  }, []);

  function save(next: Preferences) {
    const version = ++revision.current;
    setSettings(next);
    setError("");
    saving.current = saving.current.then(async () => {
      if (version !== revision.current) return;
      try {
        const stored = await invoke<Preferences>("save_playback_settings", {
          settings: next,
        });
        if (version === revision.current) setSettings(stored);
      } catch (reason) {
        if (version === revision.current) {
          setError(String(reason));
          const stored = await invoke<Preferences>(
            "get_playback_settings",
          ).catch(() => null);
          if (stored && version === revision.current) setSettings(stored);
        }
      }
    });
  }

  if (!settings)
    return <p role="status">{error || "Loading playback settings…"}</p>;
  const missing =
    settings.outputDevice &&
    !outputs.some((device) => device.name === settings.outputDevice);
  return (
    <section className="playback-settings" aria-label="Playback output settings">
      <h3>Playback output</h3>
      <label>
        Windows playback language
        <select
          value={settings.language}
          onChange={(event) =>
            save({
              ...settings,
              language: event.target.value as Preferences["language"],
              windowsVoice: null,
            })
          }
        >
          <option value="auto">Auto</option>
          <option value="en">English</option>
          <option value="ru">Russian</option>
          <option value="uk">Ukrainian</option>
        </select>
      </label>
      <label>
        Windows voice
        <select
          value={settings.windowsVoice ?? ""}
          onChange={(event) =>
            save({ ...settings, windowsVoice: event.target.value || null })
          }
        >
          <option value="">Choose by language</option>
          {settings.windowsVoice &&
            !voices.some((voice) => voice.name === settings.windowsVoice) && (
              <option value={settings.windowsVoice}>
                {settings.windowsVoice} — unavailable
              </option>
            )}
          {voices.map((voice) => (
            <option key={voice.name} value={voice.name}>
              {voice.name} · {voice.language}
            </option>
          ))}
        </select>
      </label>
      <label>
        Output device
        <select
          value={settings.outputDevice ?? ""}
          onChange={(event) =>
            save({ ...settings, outputDevice: event.target.value || null })
          }
        >
          <option value="">Windows default output</option>
          {missing && (
            <option value={settings.outputDevice!}>
              {settings.outputDevice} — unavailable
            </option>
          )}
          {outputs.map((device) => (
            <option key={device.name} value={device.name}>
              {device.name}
              {device.isDefault ? " (current default)" : ""}
            </option>
          ))}
        </select>
      </label>
      <button type="button" onClick={() => void refresh()}>
        Refresh outputs
      </button>
      <label>
        Playback volume · {Math.round(settings.volume * 100)}%
        <input
          type="range"
          min={0}
          max={100}
          step={1}
          value={Math.round(settings.volume * 100)}
          onChange={(event) =>
            save({ ...settings, volume: Number(event.target.value) / 100 })
          }
        />
      </label>
      <label>
        <input
          type="checkbox"
          checked={settings.altWheel}
          onChange={(event) =>
            save({ ...settings, altWheel: event.target.checked })
          }
        />
        Alt + mouse wheel adjusts Trayvora volume, also while audio plays
        {settings.altWheel ? ` (${Math.round(settings.volume * 100)}%)` : ""}
      </label>
      {settings.altWheel && !wheelAvailable && (
        <p className="subtle" role="status">
          Alt + mouse wheel is unavailable: Windows did not allow the mouse
          hook. Use the volume control instead.
        </p>
      )}
      {missing && (
        <p className="subtle">
          Connect the saved output device or choose another output.
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
    </section>
  );
}
