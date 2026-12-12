import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AlertCircle, LoaderCircle, Mic, Square, X } from "lucide-react";
import "./floating-voice-agent.css";
import { applyAppearance } from "./appearance";

export type FloatingVoicePhase =
  | "idle"
  | "recording"
  | "transcribing"
  | "error";
export interface FloatingVoiceIndicator {
  phase: FloatingVoicePhase;
  error?: string;
}
export interface FloatingVoiceAgentProps {
  initialPhase?: FloatingVoicePhase;
  onToggle?: () => Promise<void>;
  onHide?: () => Promise<void>;
}

export default function FloatingVoiceAgent({
  initialPhase = "idle",
  onToggle,
  onHide,
}: FloatingVoiceAgentProps) {
  const [indicator, setIndicator] = useState<FloatingVoiceIndicator>({
    phase: initialPhase,
  });
  const [pending, setPending] = useState(false);
  const [dismissError, setDismissError] = useState("");
  const locked = useRef(false);
  const alive = useRef(true);
  const eventRevision = useRef(0);

  useEffect(() => {
    alive.current = true;
    const off = listen<FloatingVoiceIndicator>(
      "voice-indicator",
      ({ payload }) => {
        if (!alive.current) return;
        if (
          !["idle", "recording", "transcribing", "error"].includes(
            payload.phase,
          )
        )
          return;
        eventRevision.current++;
        setIndicator(payload);
      },
    );
    const revision = eventRevision.current;
    void off
      .then(() => invoke<FloatingVoiceIndicator>("get_voice_indicator"))
      .then((state) => {
        if (alive.current && eventRevision.current === revision)
          setIndicator(state);
      })
      .catch(() => {});
    void invoke<{
      theme?: string;
      appearance?: Parameters<typeof applyAppearance>[1];
    }>("get_settings")
      .then((settings) => {
        if (alive.current)
          applyAppearance(
            settings.theme === "light" ||
              (settings.theme === "system" &&
                !matchMedia("(prefers-color-scheme: dark)").matches)
              ? "light"
              : "dark",
            settings.appearance,
          );
      })
      .catch(() => {});
    return () => {
      alive.current = false;
      void off.then((dispose) => dispose());
    };
  }, []);

  async function toggle() {
    if (locked.current || indicator.phase === "transcribing") return;
    locked.current = true;
    setPending(true);
    setDismissError("");
    const revision = eventRevision.current;
    try {
      if (onToggle) await onToggle();
      else await invoke("toggle_floating_voice");
    } catch (reason) {
      if (alive.current && eventRevision.current === revision)
        setIndicator({ phase: "error", error: String(reason) });
    } finally {
      locked.current = false;
      if (alive.current) setPending(false);
    }
  }

  async function hide() {
    if (
      locked.current ||
      indicator.phase === "recording" ||
      indicator.phase === "transcribing"
    )
      return;
    locked.current = true;
    setPending(true);
    try {
      if (onHide) await onHide();
      else await invoke("hide_floating_voice");
    } catch (reason) {
      if (alive.current) setDismissError(String(reason));
    } finally {
      locked.current = false;
      if (alive.current) setPending(false);
    }
  }

  const recording = indicator.phase === "recording";
  const transcribing = indicator.phase === "transcribing";
  const label = recording
    ? "Stop recording and send to agent"
    : transcribing
      ? "Transcribing and sending to agent"
      : indicator.phase === "error"
        ? "Retry voice recording"
        : "Record and send to agent";
  const detail = dismissError || indicator.error;
  return (
    <section
      className={"floating-voice-agent floating-voice-" + indicator.phase}
      aria-label="Trayvora voice agent"
    >
      <div
        className="floating-voice-grip"
        data-tauri-drag-region
        title="Move voice agent"
      />
      <button
        type="button"
        className="floating-voice-toggle"
        aria-label={label}
        title={detail || label}
        aria-pressed={recording}
        aria-busy={pending || transcribing}
        disabled={pending || transcribing}
        onClick={() => void toggle()}
      >
        {transcribing ? (
          <LoaderCircle aria-hidden="true" size={27} />
        ) : recording ? (
          <Square aria-hidden="true" size={23} fill="currentColor" />
        ) : indicator.phase === "error" ? (
          <AlertCircle aria-hidden="true" size={27} />
        ) : (
          <Mic aria-hidden="true" size={27} />
        )}
        {recording && (
          <span className="floating-recording-dot" aria-hidden="true" />
        )}
      </button>
      <button
        type="button"
        className="floating-voice-dismiss"
        title="Hide voice agent"
        aria-label="Hide voice agent"
        disabled={pending || recording || transcribing}
        onClick={() => void hide()}
      >
        <X aria-hidden="true" size={12} />
      </button>
      <span
        className="floating-voice-status"
        role={detail ? "alert" : "status"}
      >
        {detail || label}
      </span>
    </section>
  );
}
