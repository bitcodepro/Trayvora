import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

const rules = [
  ["forwardToCodex", "Forward a Claude reply to Codex"],
  ["forwardToClaude", "Forward a Codex reply to Claude"],
  ["discussWithCodex", "Ask Claude to discuss with Codex"],
  ["discussWithClaude", "Ask Codex to discuss with Claude"],
] as const;

type Options = { enabled: boolean; builtIn: boolean } & Record<
  (typeof rules)[number][0],
  string[]
>;

export default function RoutingPhraseSettings() {
  const [options, setOptions] = useState<Options | null>(null);
  const [feedback, setFeedback] = useState("");
  const [error, setError] = useState(false);
  const edited = useRef<Options | null>(null);
  const pending = useRef<Options | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const writes = useRef(Promise.resolve());
  const revision = useRef(0);
  const mounted = useRef(false);

  function flush() {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    const value = pending.current;
    if (!value) return;
    pending.current = null;
    const version = revision.current;
    writes.current = writes.current.then(async () => {
      try {
        await invoke("save_key_phrases", { options: value });
        if (mounted.current && version === revision.current) {
          setError(false);
          setFeedback("Routing phrases saved.");
        }
      } catch (reason) {
        if (mounted.current && version === revision.current) {
          setError(true);
          setFeedback(String(reason));
        }
      }
    });
  }

  useEffect(() => {
    mounted.current = true;
    void invoke<Options>("get_key_phrases")
      .then((value) => {
        if (!mounted.current) return;
        edited.current = value;
        setOptions(value);
      })
      .catch((reason) => {
        if (mounted.current) {
          setError(true);
          setFeedback(String(reason));
        }
      });
    return () => {
      mounted.current = false;
      flush();
    };
  }, []);

  function update(patch: Partial<Options>) {
    if (!edited.current) return;
    const next = { ...edited.current, ...patch };
    edited.current = next;
    pending.current = next;
    revision.current++;
    setOptions(next);
    setError(false);
    setFeedback("Saving routing phrases…");
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = setTimeout(flush, 300);
  }

  return (
    <details className="voice-capture-settings">
      <summary>Routing phrases</summary>
      <p className="subtle">
        Use phrases such as “обсуди с Клодом” or “… перешли Клоду” anywhere in
        a message sent from the discussion composer. One phrase per line. A
        forwarding phrase is removed from the sent text. An explicitly selected
        review or discussion takes priority.
      </p>
      {options && (
        <>
          <label>
            <input
              type="checkbox"
              checked={options.enabled}
              onChange={(event) => update({ enabled: event.target.checked })}
            />
            Recognize routing phrases
          </label>
          <label>
            <input
              type="checkbox"
              checked={options.builtIn}
              disabled={!options.enabled}
              onChange={(event) => update({ builtIn: event.target.checked })}
            />
            Also catch built-in variations (other word forms, “потом/затем/then
            …”, → Claude, #codex)
          </label>
          {rules.map(([key, label]) => (
            <label key={key}>
              {label}
              <textarea
                rows={4}
                maxLength={6500}
                value={options[key].join("\n")}
                onBlur={flush}
                onChange={(event) => update({ [key]: event.target.value.split("\n") })}
              />
            </label>
          ))}
        </>
      )}
      <p role={error ? "alert" : "status"} className="subtle">
        {feedback || (!options ? "Loading routing phrases…" : "")}
      </p>
    </details>
  );
}
