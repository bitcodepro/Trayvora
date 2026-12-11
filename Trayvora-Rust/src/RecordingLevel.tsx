import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Summary = {
  recording: boolean;
  level: number;
  loudest: number;
  seconds: number;
  silent: boolean;
};

const percent = (value: number) => Math.round(Math.min(1, value) * 100);
const clock = (seconds: number) =>
  `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;

/** Live input level while recording, then the length and loudest level of the last recording. */
export default function RecordingLevel({ active }: { active: boolean }) {
  const [summary, setSummary] = useState<Summary | null>(null);
  useEffect(() => {
    let stopped = false;
    const poll = async () => {
      try {
        const value = await invoke<Summary | null>("get_recording_level");
        if (!stopped) setSummary(value);
      } catch {
        if (!stopped) setSummary(null);
      }
    };
    void poll();
    // While idle, read the final summary again once the stopped recording has been checked.
    const timers = active
      ? [window.setInterval(() => void poll(), 120)]
      : [600, 1500].map((delay) => window.setTimeout(() => void poll(), delay));
    return () => {
      stopped = true;
      timers.forEach((timer) => window.clearTimeout(timer));
      timers.forEach((timer) => window.clearInterval(timer));
    };
  }, [active]);
  if (!summary) return null;
  if (summary.recording)
    return (
      <span className="recording-level" role="status" aria-live="off">
        <meter
          min={0}
          max={100}
          value={percent(summary.level)}
          aria-label="Recording level"
          style={{ width: 64, verticalAlign: "middle" }}
        />{" "}
        {clock(summary.seconds)}
      </span>
    );
  if (active) return null;
  return (
    <span className="recording-level subtle" role="status">
      <span>Recorded</span> {summary.seconds.toFixed(1)} <span>sec</span>
      {" · "}
      <span>Loudest level</span> {percent(summary.loudest)}%
      {summary.silent ? <> · <span>Silence</span></> : null}
    </span>
  );
}
