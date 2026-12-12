import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./portable-update-dialog.css";

interface UpdateInfo {
  state: "unconfigured" | "current" | "available";
  version?: string;
  currentVersion: string;
  size?: number;
}
interface UpdateProgress {
  phase: "downloading" | "verifying" | "restarting";
  received?: number;
  total?: number;
}
function size(value?: number) {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? (value / 1024 ** 2).toLocaleString(undefined, {
        maximumFractionDigits: 1,
      }) + " MB"
    : "";
}

export default function PortableUpdateDialog() {
  const [open, setOpen] = useState(false);
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [checking, setChecking] = useState(false);
  const [applying, setApplying] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [error, setError] = useState("");
  const locked = useRef(false);
  const alive = useRef(true);
  const committing = useRef(false);

  useEffect(() => {
    alive.current = true;
    const off = listen<UpdateProgress>(
      "portable-update-progress",
      ({ payload }) => {
        if (!alive.current || !locked.current) return;
        if (!["downloading", "verifying", "restarting"].includes(payload.phase))
          return;
        committing.current = payload.phase === "restarting";
        setProgress(payload);
      },
    );
    return () => {
      alive.current = false;
      void off.then((dispose) => dispose());
    };
  }, []);

  async function check() {
    if (locked.current) return;
    locked.current = true;
    setOpen(true);
    setChecking(true);
    setInfo(null);
    setProgress(null);
    setError("");
    committing.current = false;
    try {
      const result = await invoke<UpdateInfo>("check_portable_update");
      if (alive.current) setInfo(result);
    } catch (reason) {
      if (alive.current) setError(String(reason));
    } finally {
      locked.current = false;
      if (alive.current) setChecking(false);
    }
  }

  async function update() {
    if (locked.current || info?.state !== "available") return;
    locked.current = true;
    committing.current = false;
    setApplying(true);
    setProgress({ phase: "downloading" });
    setError("");
    try {
      await invoke("apply_portable_update");
      committing.current = true;
      if (alive.current) setProgress({ phase: "restarting" });
    } catch (reason) {
      committing.current = false;
      if (alive.current) {
        setError(String(reason));
        setProgress(null);
      }
    } finally {
      if (!committing.current) {
        locked.current = false;
        if (alive.current) {
          setApplying(false);
          setCancelling(false);
        }
      }
    }
  }

  async function cancel() {
    if (committing.current || cancelling || checking) return;
    if (!applying) {
      setOpen(false);
      return;
    }
    setCancelling(true);
    try {
      await invoke("cancel_portable_update");
    } catch (reason) {
      if (alive.current) {
        setError(String(reason));
        setCancelling(false);
      }
    }
  }

  const restarting = progress?.phase === "restarting";
  const total =
    typeof progress?.total === "number" &&
    Number.isFinite(progress.total) &&
    progress.total > 0
      ? progress.total
      : info?.size;
  const received =
    typeof progress?.received === "number" && Number.isFinite(progress.received)
      ? Math.max(0, progress.received)
      : undefined;
  const title = checking
    ? "Checking for updates…"
    : restarting
      ? "Restarting Trayvora…"
      : progress?.phase === "verifying"
        ? "Verifying update…"
        : applying
          ? "Downloading update…"
          : info?.state === "available"
            ? "An update is available"
            : info?.state === "current"
              ? "You are up to date"
              : info?.state === "unconfigured"
                ? "Update source is not configured"
                : "Could not check for updates";

  return (
    <>
      <button
        type="button"
        disabled={checking || applying}
        onClick={() => void check()}
      >
        Check for updates
      </button>
      {open && (
        <div
          className="portable-update-backdrop"
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              void cancel();
            }
          }}
        >
          <section
            className="portable-update-dialog"
            role="dialog"
            aria-modal="true"
            aria-labelledby="portable-update-title"
            aria-busy={checking || applying}
          >
            <h2 id="portable-update-title">{title}</h2>
            {info && (
              <p className="subtle">
                Installed version {info.currentVersion}
                {info.state === "available" && info.version
                  ? " · Available " + info.version
                  : ""}
              </p>
            )}
            {info?.state === "unconfigured" && (
              <p>
                A release source must be configured before updates can be
                checked.
              </p>
            )}
            {info?.state === "available" && !applying && (
              <p>
                Update Trayvora and restart the application
                {info.size ? " · " + size(info.size) : ""}.
              </p>
            )}
            {progress && (
              <div className="portable-update-progress" role="status">
                <progress
                  aria-label={title}
                  max={total && total > 0 ? total : 1}
                  value={
                    received !== undefined &&
                    total &&
                    progress.phase === "downloading"
                      ? Math.min(received, total)
                      : undefined
                  }
                />
                {progress.phase === "downloading" && (
                  <span>
                    {received !== undefined
                      ? size(received)
                      : "Preparing download…"}
                    {total ? " / " + size(total) : ""}
                  </span>
                )}
                {progress.phase === "verifying" && (
                  <span>Checking the downloaded package.</span>
                )}
                {restarting && (
                  <span>The updated application will open automatically.</span>
                )}
                {cancelling && <span>Cancellation requested…</span>}
              </div>
            )}
            {error && (
              <div className="error" role="alert">
                {error}
              </div>
            )}
            <footer>
              <button
                type="button"
                autoFocus
                disabled={checking || restarting || cancelling}
                onClick={() => void cancel()}
              >
                {applying || info?.state === "available" ? "Cancel" : "Close"}
              </button>
              {info?.state === "available" && (
                <button
                  type="button"
                  className="primary"
                  disabled={checking || applying}
                  onClick={() => void update()}
                >
                  Update
                </button>
              )}
              {!info && !checking && (
                <button type="button" onClick={() => void check()}>
                  Try again
                </button>
              )}
            </footer>
          </section>
        </div>
      )}
    </>
  );
}
