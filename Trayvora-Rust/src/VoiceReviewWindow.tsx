import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import VoiceReview, { type VoiceReviewRecord } from "./VoiceReview";
import { applyAppearance, type Appearance } from "./appearance";
import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import "./theme.css";
import "./app.css";
import "./appearance.css";

type Review = VoiceReviewRecord & {
  sendShortcut?: string;
  appearance?: Appearance;
  theme?: "dark" | "light" | "system";
};

export default function VoiceReviewWindow() {
  const [review, setReview] = useState<Review | null>(null);
  const [error, setError] = useState("");
  const container = useRef<HTMLDivElement>(null);
  const current = useRef<Review | null>(null);
  current.current = review;

  useEffect(() => {
    let alive = true;
    let revision = 0;
    const disposers: (() => void)[] = [];
    const accept = (value: Review | null) => {
      if (alive) {
        setReview(value);
        setError("");
      }
    };
    async function connect() {
      const changed = await listen<Review | null>(
        "voice-review-changed",
        ({ payload }) => {
          revision++;
          accept(payload);
        },
      );
      if (!alive) {
        changed();
        return;
      }
      disposers.push(changed);
      const send = await listen<{ id?: string } | null>(
        "voice-review-send",
        ({ payload }) => {
          const target = current.current;
          if (!target || (payload?.id && payload.id !== target.id)) return;
          container.current
            ?.querySelector<HTMLButtonElement>(".voice-review-send")
            ?.click();
        },
      );
      if (!alive) {
        send();
        return;
      }
      disposers.push(send);
      const before = revision;
      const initial = await invoke<Review | null>("get_voice_review");
      if (revision === before) accept(initial);
    }
    void connect().catch((reason) => {
      if (alive) setError(String(reason));
    });
    return () => {
      alive = false;
      disposers.forEach((dispose) => dispose());
    };
  }, []);

  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const theme =
        review?.theme === "light"
          ? "light"
          : review?.theme === "system" && !media.matches
            ? "light"
            : "dark";
      applyAppearance(theme, review?.appearance);
    };
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [review?.theme, review?.appearance]);

  return (
    <div
      ref={container}
      style={{
        padding: 8,
        height: "100%",
        display: "flex",
        alignItems: "flex-start",
        justifyContent: "center",
        overflow: "auto",
      }}
    >
      {review ? (
        <VoiceReview
          key={review.id}
          review={review}
          sendShortcut={review.sendShortcut}
          error={error}
          onSend={async (id, text) => {
            await invoke("send_voice_review", { id, text });
          }}
          onDiscard={async (id) => {
            await invoke("discard_voice_review", { id });
          }}
        />
      ) : error ? (
        <p role="alert">{error}</p>
      ) : (
        <p role="status">Waiting for dictation…</p>
      )}
    </div>
  );
}
