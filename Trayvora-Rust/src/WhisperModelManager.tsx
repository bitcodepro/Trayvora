import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./whisper-model-manager.css";

export interface WhisperModel {
  id: string;
  filename: string;
  bytes: number;
  state: "missing" | "invalid" | "unverified" | "verified";
}
interface Progress {
  model: string;
  phase: string;
  downloaded: number;
  total: number;
}
export interface WhisperModelManagerProps {
  selectedId?: string;
  onSelect?: (id: string) => void;
}

function bytes(value: number) {
  if (!Number.isFinite(value) || value < 0) return "Unknown size";
  if (value < 1024) return value + " B";
  const unit = value >= 1024 ** 3 ? 1024 ** 3 : 1024 ** 2;
  return (
    (value / unit).toLocaleString(undefined, { maximumFractionDigits: 1 }) +
    (unit === 1024 ** 3 ? " GB" : " MB")
  );
}

export default function WhisperModelManager({
  selectedId = "base",
  onSelect,
}: WhisperModelManagerProps) {
  const [models, setModels] = useState<WhisperModel[]>([]);
  const [selected, setSelected] = useState(selectedId);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const locked = useRef(false);
  const alive = useRef(true);
  const request = useRef(0);

  useEffect(() => {
    setSelected(selectedId);
  }, [selectedId]);

  async function refresh() {
    const version = ++request.current;
    try {
      const result = await invoke<WhisperModel[]>("list_whisper_models");
      if (alive.current && version === request.current) setModels(result);
    } catch (reason) {
      if (alive.current && version === request.current)
        setError(String(reason));
    } finally {
      if (alive.current && version === request.current) setLoading(false);
    }
  }

  useEffect(() => {
    alive.current = true;
    void refresh();
    const off = listen<Progress>("whisper-model-progress", ({ payload }) => {
      if (alive.current) setProgress(payload);
    });
    return () => {
      alive.current = false;
      request.current++;
      void off.then((dispose) => dispose());
    };
  }, []);

  async function operate(
    model: WhisperModel,
    command: "download_whisper_model" | "verify_whisper_model",
  ) {
    if (locked.current) return;
    locked.current = true;
    setBusy(model.id);
    setError("");
    setStatus(
      command === "download_whisper_model"
        ? "Downloading model…"
        : "Verifying model…",
    );
    setProgress({
      model: model.id,
      phase: command === "download_whisper_model" ? "downloading" : "verifying",
      downloaded: 0,
      total: model.bytes,
    });
    try {
      await invoke(command, { id: model.id });
      if (alive.current) {
        setStatus(
          command === "download_whisper_model"
            ? "Model download finished."
            : "Model verification finished.",
        );
        await refresh();
      }
    } catch (reason) {
      if (alive.current) {
        setError(String(reason));
        setStatus("");
        await refresh();
      }
    } finally {
      locked.current = false;
      if (alive.current) {
        setBusy(null);
        setProgress(null);
      }
    }
  }

  async function cancel() {
    try {
      await invoke("cancel_whisper_model");
      if (alive.current) setStatus("Cancellation requested…");
    } catch (reason) {
      if (alive.current) setError(String(reason));
    }
  }

  const active =
    progress && (busy === null || progress.model === busy) ? progress : null;
  const total =
    active && Number.isFinite(active.total) && active.total > 0
      ? active.total
      : undefined;
  const complete =
    active && total && Number.isFinite(active.downloaded)
      ? Math.max(0, Math.min(active.downloaded, total))
      : undefined;

  return (
    <section
      className="whisper-model-manager"
      aria-label="Local Whisper models"
    >
      <div className="whisper-model-heading">
        <h3>Local Whisper models</h3>
        <button
          type="button"
          disabled={busy !== null}
          onClick={() => {
            setLoading(true);
            void refresh();
          }}
        >
          Refresh
        </button>
      </div>
      <p className="subtle">
        Choose a model, then download or verify its local file.
      </p>
      {loading && <p role="status">Loading models…</p>}
      <div className="whisper-model-list">
        {models.map((model) => (
          <article
            className={
              selected === model.id ? "whisper-model selected" : "whisper-model"
            }
            key={model.id}
          >
            <label>
              <input
                type="radio"
                name="whisper-model-selection"
                checked={selected === model.id}
                onChange={() => {
                  setSelected(model.id);
                  onSelect?.(model.id);
                }}
              />
              <span>
                <strong>{model.id}</strong>
                <span className="subtle" title={model.filename}>
                  {model.filename}
                </span>
              </span>
            </label>
            <span className="whisper-model-size">{bytes(model.bytes)}</span>
            <span className="whisper-model-state">
              {
                {
                  missing: "Not downloaded",
                  invalid: "Invalid file",
                  unverified: "Needs verification",
                  verified: "Verified",
                }[model.state]
              }
            </span>
            <div className="whisper-model-actions">
              {model.state !== "verified" && (
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => void operate(model, "download_whisper_model")}
                >
                  {model.state === "missing" ? "Download" : "Download again"}
                </button>
              )}
              {model.state !== "missing" && (
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => void operate(model, "verify_whisper_model")}
                >
                  Verify
                </button>
              )}
            </div>
          </article>
        ))}
      </div>
      {active && (
        <div
          className="whisper-model-progress"
          aria-label={"Model operation for " + active.model}
        >
          <span>
            {active.model} · {active.phase}
          </span>
          <progress
            aria-label="Model operation progress"
            max={total ?? 1}
            value={complete}
          />
          <span className="subtle">
            {bytes(active.downloaded)}
            {total ? " / " + bytes(total) : ""}
          </span>
          <button type="button" onClick={() => void cancel()}>
            Cancel
          </button>
        </div>
      )}
      {error && (
        <div className="error" role="alert">
          {error}
        </div>
      )}
      <p className="subtle" role="status">
        {status}
      </p>
    </section>
  );
}
