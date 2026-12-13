import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { X } from "lucide-react";
import "./shell-logs.css";

type ErrorEntry = {
  time: number;
  where: string;
  context?: string;
  type: string;
  message: string;
  details: string;
  text: string;
};

type ActivityEntry = { time: number; kind: string; text: string };

function stamp(time: number) {
  return new Date(time).toLocaleString(undefined, {
    day: "2-digit",
    month: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

function useLog<T>(command: string, event: string) {
  const [rows, setRows] = useState<T[]>([]);
  const [status, setStatus] = useState("Loading…");
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    let active = true;
    invoke<T[]>(command).then(
      (entries) => {
        if (!active) return;
        setRows(entries);
        setStatus("");
      },
      (error) => {
        if (active) setStatus(String(error));
      },
    );
    return () => {
      active = false;
    };
  }, [command, revision]);
  useEffect(() => {
    const changed = listen(event, () => setRevision((value) => value + 1));
    return () => {
      void changed.then((off) => off());
    };
  }, [event]);
  return { rows, status, refresh: () => setRevision((value) => value + 1) };
}

function Frame(props: {
  title: string;
  description: string;
  close: () => void;
  actions: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <div
      className="modal-backdrop"
      onKeyDown={(event) => {
        if (event.key === "Escape") props.close();
      }}
    >
      <section
        className="modal shell-log"
        role="dialog"
        aria-modal="true"
        aria-label={props.title}
      >
        <div className="bar">
          <h2>{props.title}</h2>
          <div className="spacer" />
          <button aria-label="Close" onClick={props.close} autoFocus>
            <X size={16} />
          </button>
        </div>
        <p className="subtle">{props.description}</p>
        <div className="bar">{props.actions}</div>
        {props.children}
      </section>
    </div>
  );
}

async function copy(text: string) {
  await navigator.clipboard.writeText(text);
}

/** Errors from the last 7 days, newest first, each with where it happened and the details. */
export function ErrorLogDialog({ close }: { close: () => void }) {
  const { rows, status } = useLog<ErrorEntry>(
    "error_log_entries",
    "error-log-changed",
  );
  const [notice, setNotice] = useState("");
  return (
    <Frame
      title="Error log"
      description="Errors from anywhere in Trayvora during the last 7 days: when, where, which chat or session, and the details. Older entries are removed. Message text and keys are not recorded."
      close={close}
      actions={
        <>
          <button
            type="button"
            disabled={rows.length === 0}
            onClick={() =>
              void copy(rows.map((row) => row.text).join("\n\n----\n\n")).then(
                () => setNotice("Copied."),
                (error) => setNotice(String(error)),
              )
            }
          >
            Copy all
          </button>
          <button
            type="button"
            disabled={rows.length === 0}
            onClick={() =>
              void invoke("clear_error_log").catch((error) =>
                setNotice(String(error)),
              )
            }
          >
            Clear
          </button>
          {notice && <span role="status">{notice}</span>}
        </>
      }
    >
      {status && <p role="status">{status}</p>}
      {!status && rows.length === 0 && (
        <p className="subtle">No errors in the last 7 days.</p>
      )}
      <ul className="shell-log-list">
        {rows.map((row, index) => (
          <li key={`${row.time}-${index}`} className="shell-log-entry">
            <div className="shell-log-head">
              <span className="subtle">
                {stamp(row.time)} · <span data-i18n-skip>{row.where}</span>
                {row.context && (
                  <span data-i18n-skip> · {row.context}</span>
                )}
              </span>
              <button
                type="button"
                onClick={() =>
                  void copy(row.text).then(
                    () => setNotice("Copied."),
                    (error) => setNotice(String(error)),
                  )
                }
              >
                Copy
              </button>
            </div>
            <strong className="shell-log-message" data-i18n-skip>
              {row.type}: {row.message}
            </strong>
            {row.details && row.details !== row.message && (
              <details>
                <summary>Details</summary>
                <pre>{row.details}</pre>
              </details>
            )}
          </li>
        ))}
      </ul>
    </Frame>
  );
}

/** The last 30 shortcut presses and what came of them, newest first. */
export function ActivityDialog({ close }: { close: () => void }) {
  const { rows, status } = useLog<ActivityEntry>(
    "activity_log_entries",
    "activity-log-changed",
  );
  return (
    <Frame
      title="Activity"
      description="The last 30 shortcut presses and what happened: recording, recognized speech, OpenAI requests. Older entries are removed."
      close={close}
      actions={
        <button
          type="button"
          disabled={rows.length === 0}
          onClick={() => void invoke("clear_activity_log")}
        >
          Clear
        </button>
      }
    >
      {status && <p role="status">{status}</p>}
      {!status && rows.length === 0 && (
        <p className="subtle">
          Nothing yet. Press a shortcut and it shows up here.
        </p>
      )}
      <ul className="shell-log-list">
        {rows.map((row, index) => (
          <li key={`${row.time}-${index}`} className="shell-activity-row">
            <time className="subtle">{stamp(row.time)}</time>
            <strong>{row.kind}</strong>
            <span>{row.text}</span>
          </li>
        ))}
      </ul>
    </Frame>
  );
}

/** Header buttons that open the error log and the activity list. */
export default function ShellLogButtons() {
  const [open, setOpen] = useState<"errors" | "activity" | null>(null);
  useEffect(() => {
    const tray = listen<string>("tray-open", ({ payload }) => {
      if (payload === "error-log") setOpen("errors");
      if (payload === "activity") setOpen("activity");
    });
    return () => {
      void tray.then((off) => off());
    };
  }, []);
  return (
    <>
      <button type="button" onClick={() => setOpen("activity")}>
        Activity
      </button>
      <button type="button" onClick={() => setOpen("errors")}>
        Error log
      </button>
      {open === "errors" && <ErrorLogDialog close={() => setOpen(null)} />}
      {open === "activity" && <ActivityDialog close={() => setOpen(null)} />}
    </>
  );
}
