import { useEffect, useId, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  LoaderCircle,
  MessageCircleQuestion,
  Terminal,
  X,
} from "lucide-react";
import "./work-log.css";

export interface AgentActivity {
  id: string;
  kind: string;
  label: string;
  status: string;
  command?: string;
  output?: string;
  error?: string;
  exitCode?: number;
  summary?: string;
  append?: boolean;
}
export interface ToolDetailsProps {
  step: AgentActivity;
  onAsk?: (step: AgentActivity, selectedText?: string) => void;
  askDisabled?: boolean;
}
function StateIcon({ status }: { status: string }) {
  if (["failed", "error"].includes(status)) return <CircleAlert size={14} />;
  if (["cancelled", "interrupted"].includes(status)) return <X size={14} />;
  if (["completed", "complete", "success", "succeeded"].includes(status))
    return <Check size={14} />;
  if (["running", "started", "working", "pending"].includes(status))
    return <LoaderCircle size={14} className="work-log-spinner" />;
  return <Terminal size={14} />;
}
export function ToolDetails({
  step,
  onAsk,
  askDisabled = false,
}: ToolDetailsProps) {
  const detail = useRef<HTMLDivElement>(null);
  const [quote, setQuote] = useState<{ id: string; text: string } | null>(null);
  function capture() {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || !selection.rangeCount) {
      setQuote(null);
      return;
    }
    const range = selection.getRangeAt(0);
    if (
      detail.current?.contains(range.startContainer) &&
      detail.current.contains(range.endContainer)
    )
      setQuote({ id: step.id, text: selection.toString() });
    else setQuote(null);
  }
  useEffect(() => {
    document.addEventListener("selectionchange", capture);
    return () => document.removeEventListener("selectionchange", capture);
  }, [step.id]);
  function ask() {
    const selection = window.getSelection();
    let text: string | undefined;
    if (selection?.rangeCount && !selection.isCollapsed) {
      const range = selection.getRangeAt(0);
      if (
        detail.current?.contains(range.startContainer) &&
        detail.current.contains(range.endContainer)
      )
        text = selection.toString();
    }
    onAsk?.(step, text);
  }
  return (
    <div className="tool-details" aria-label={"Details for " + step.label}>
      <div className="tool-details-top">
        <strong>{step.label}</strong>
        <span className={"work-log-status work-log-status-" + step.status}>
          {step.status}
        </span>
        {step.exitCode != null && (
          <span className="tool-details-exit">Exit {step.exitCode}</span>
        )}
      </div>
      <div
        ref={detail}
        className="tool-details-content"
        onMouseUp={capture}
        onKeyUp={capture}
      >
        {step.summary && (
          <div className="tool-details-section">
            <span>Agent update</span>
            <p>{step.summary}</p>
          </div>
        )}
        {step.command != null && (
          <div className="tool-details-section">
            <span>Command</span>
            <pre>{step.command}</pre>
          </div>
        )}
        {step.output != null && (
          <div className="tool-details-section">
            <span>Output</span>
            <pre>{step.output || "(No output)"}</pre>
          </div>
        )}
        {step.error && (
          <div className="tool-details-section tool-details-error">
            <span>Error</span>
            <pre>{step.error}</pre>
          </div>
        )}
        {!step.summary &&
          step.command == null &&
          step.output == null &&
          !step.error && (
            <p className="tool-details-empty">
              The agent did not provide additional details for this step.
            </p>
          )}
      </div>
      {onAsk && (
        <button
          type="button"
          className="tool-details-ask"
          disabled={askDisabled}
          onMouseDown={(event) => event.preventDefault()}
          onClick={ask}
        >
          <MessageCircleQuestion size={14} />
          {quote?.id === step.id
            ? "Ask about selected text"
            : "Ask about this step"}
        </button>
      )}
    </div>
  );
}
export interface WorkLogProps {
  agent: string;
  steps?: AgentActivity[];
  legacy?: string[];
  working?: boolean;
  onAsk?: (step: AgentActivity, selectedText?: string) => void;
  askDisabled?: boolean;
}
export default function WorkLog({
  agent,
  steps = [],
  legacy = [],
  working = false,
  onAsk,
  askDisabled = false,
}: WorkLogProps) {
  const [expanded, setExpanded] = useState(false);
  // Undefined follows the latest activity. Null deliberately hides the details.
  const [selectedId, setSelectedId] = useState<string | null>();
  const uid = useId();
  const entries: AgentActivity[] = [
    ...legacy.map((label, index) => ({
      id: "legacy-" + index, kind: "legacy", label, status: "recorded",
    })),
    ...steps,
  ];
  if (!entries.length) return null;
  const failures = steps.filter(step =>
    step.status === "failed" || step.status === "error" || (step.exitCode != null && step.exitCode !== 0));
  const failed = failures.at(-1);
  const latest = entries[entries.length - 1];
  const live = working && [...steps].reverse().find(step =>
    ["running", "started", "working", "pending"].includes(step.status));
  const featured = live || failed || latest;
  const selected = selectedId === undefined ? featured : entries.find(step => step.id === selectedId);
  const stepCount = entries.length + (entries.length === 1 ? " step" : " steps");
  const label = featured.command || featured.summary || featured.label;
  const error = failed && (failed.error || failed.output || (failed.exitCode != null ? "Exit " + failed.exitCode : ""));
  const summary = working && !live && !failed && !latest.command
    ? latest.summary || latest.label : label;
  return (
    <section className={"work-log" + (working ? " is-working" : "")}
      aria-label={agent + " work log"}>
      <button type="button" className="work-log-toggle" aria-expanded={expanded}
        aria-controls={expanded ? uid : undefined} title={["Work log · " + stepCount, summary, error].filter(Boolean).join("\n")}
        onClick={() => setExpanded(value => !value)}>
        {working ? <LoaderCircle size={14} className="work-log-spinner" /> :
          expanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
        {!working && <span className={"work-log-status-" + featured.status}>
          <StateIcon status={featured.status}/>
        </span>}
        <span className={"work-log-current" + (featured.command ? " is-command" : "")}>{summary}</span>
        {failed && <span className="work-log-failure" title={error || failed.label}>
          {failures.length} failed{!live && failed.exitCode != null && " · Exit " + failed.exitCode}
        </span>}
        {!working && entries.length > 1 && <span className="work-log-count">· {stepCount}</span>}
        {working && (expanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />)}
      </button>
      {expanded && (
        <div id={uid} className="work-log-body">
          <div className="work-log-caption">
            <strong>Work log</strong><span>{stepCount}</span>
            {working && <span className="work-log-live">Live</span>}
            {selectedId !== undefined && <button type="button" onClick={() => setSelectedId(undefined)}>Follow current step</button>}
          </div>
          <div className="work-log-list" role="list" aria-label="Agent steps">
            {entries.map((step) => (
              <div role="listitem" key={step.id}>
                <button
                  type="button"
                  className={
                    "work-log-step" +
                    (selected?.id === step.id ? " is-selected" : "")
                  }
                  aria-expanded={selected?.id === step.id}
                  aria-controls={uid + "-details"}
                  onClick={() =>
                    setSelectedId((previous) =>
                      (previous === undefined ? featured.id : previous) === step.id ? null : step.id,
                    )
                  }
                >
                  <span
                    className={
                      "work-log-step-icon work-log-status-" + step.status
                    }
                  >
                    <StateIcon status={step.status} />
                  </span>
                  <span className="work-log-step-label" title={step.command || step.label}>
                    {step.command || step.label}
                  </span>
                  <span
                    className={"work-log-status work-log-status-" + step.status}
                  >
                    {step.status}
                  </span>
                  {step.exitCode != null && step.exitCode !== 0 && (
                    <span className="work-log-exit">Exit {step.exitCode}</span>
                  )}
                </button>
              </div>
            ))}
          </div>
          {selected && (
            <div id={uid + "-details"} onMouseDownCapture={() => setSelectedId(selected.id)} onFocusCapture={() => setSelectedId(selected.id)}>
              <ToolDetails
                key={selected.id}
                step={selected}
                onAsk={onAsk}
                askDisabled={askDisabled}
              />
            </div>
          )}
        </div>
      )}
    </section>
  );
}
export { WorkLog };
