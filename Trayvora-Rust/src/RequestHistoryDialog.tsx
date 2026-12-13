import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import "./request-history.css";

type Status =
  | "Running"
  | "Completed"
  | "Interrupted"
  | "Cancelled"
  | "Failed"
  | "Unknown";

type Summary = {
  id: string;
  started: number;
  status: Status;
  preview: string;
  chatId?: string | null;
  chatTitle?: string | null;
  messageId?: string | null;
};

type Details = {
  summary: Summary;
  finished?: number | null;
  prompt: string;
  answer: string;
  detail?: string | null;
  toolSummary: string;
};

type Chat = { id: string; title: string };

const when = (time: number) => new Date(time).toLocaleString();

/** Requests with their saved answers and tool activity, per discussion or for all chats. */
export default function RequestHistoryDialog({
  currentChat,
  currentTitle,
  discussionIds,
  close,
  openRequest,
}: {
  currentChat: string | null;
  currentTitle: string | null;
  discussionIds: Set<string>;
  close: () => void;
  openRequest: (sessionId: string, messageId: string) => void;
}) {
  const [chats, setChats] = useState<Chat[]>([]);
  const [chat, setChat] = useState<string | null>(currentChat);
  const [allChats, setAllChats] = useState(!currentChat);
  const [errorsOnly, setErrorsOnly] = useState(false);
  const [rows, setRows] = useState<Summary[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [entry, setEntry] = useState<Details | null>(null);
  const [status, setStatus] = useState("Loading requests…");
  const [loading, setLoading] = useState(true);
  const [revision, setRevision] = useState(0);
  const selectVersion = useRef(0);

  useEffect(() => {
    invoke<{ chats: Chat[]; active?: string | null }>("history_chats").then(
      ({ chats, active }) => {
        setChats(chats);
        if (!currentChat) {
          const initial = active ?? chats[0]?.id ?? null;
          setChat(initial);
          setAllChats(!initial);
        }
      },
      (error) => setStatus(String(error)),
    );
  }, [currentChat]);

  useEffect(() => {
    let active = true;
    setLoading(true);
    invoke<Summary[]>("history_requests", {
      chatId: allChats ? null : chat,
      errorsOnly,
    }).then(
      (entries) => {
        if (!active) return;
        setRows(entries);
        setSelected((previous) =>
          entries.some((row) => row.id === previous)
            ? previous
            : (entries[0]?.id ?? null),
        );
        setStatus(entries.length ? "" : "No saved requests yet.");
        setLoading(false);
      },
      () => {
        if (!active) return;
        setStatus(
          "History is unavailable. Check the history folder and access permissions.",
        );
        setLoading(false);
      },
    );
    return () => {
      active = false;
    };
  }, [chat, allChats, errorsOnly, revision]);

  useEffect(() => {
    const version = ++selectVersion.current;
    setEntry(null);
    if (!selected) return;
    invoke<Details | null>("history_request", { id: selected }).then(
      (details) => {
        if (version !== selectVersion.current) return;
        if (!details) setStatus("This request is no longer in history.");
        setEntry(details);
      },
      () => {
        if (version === selectVersion.current)
          setStatus("Could not open this request.");
      },
    );
  }, [selected, revision]);

  async function remove() {
    if (!entry || entry.summary.status === "Running") return;
    try {
      await invoke("history_delete", { id: entry.summary.id });
      setRevision((value) => value + 1);
    } catch {
      setStatus("Could not delete this request.");
    }
  }

  function chooseChat(id: string) {
    setChat(id);
    void invoke("history_select_chat", { id }).catch(() => undefined);
  }

  const options =
    currentChat && !chats.some((item) => item.id === currentChat)
      ? [{ id: currentChat, title: currentTitle ?? currentChat }, ...chats]
      : chats;
  const summary = entry?.summary;
  const description = summary
    ? [
        summary.status +
          " · " +
          when(summary.started) +
          (entry?.finished ? " → " + when(entry.finished) : ""),
        entry?.detail,
      ]
        .filter(Boolean)
        .join(" · ")
    : "";

  return (
    <div
      className="modal-backdrop"
      onKeyDown={(event) => {
        if (event.key === "Escape") close();
      }}
    >
      <section
        className="modal request-history"
        role="dialog"
        aria-modal="true"
        aria-label="Request history"
      >
        <div className="bar">
          <h2>Request history</h2>
          <div className="spacer" />
          <button aria-label="Close history" onClick={close} autoFocus>
            <X size={16} />
          </button>
        </div>
        <div className="request-history-body">
          <aside className="request-history-list">
            <label>
              <input
                type="checkbox"
                checked={allChats}
                onChange={(event) => setAllChats(event.target.checked)}
              />{" "}
              Show requests from all chats
            </label>
            {!allChats && (
              <select
                aria-label="Chat"
                value={chat ?? ""}
                onChange={(event) => chooseChat(event.target.value)}
                data-i18n-skip
              >
                {options.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.title}
                  </option>
                ))}
              </select>
            )}
            <label>
              <input
                type="checkbox"
                checked={errorsOnly}
                onChange={(event) => setErrorsOnly(event.target.checked)}
              />{" "}
              Errors only
            </label>
            <p className="subtle">Recent requests</p>
            <ul role="listbox" aria-label="Recent requests">
              {rows.map((row) => (
                <li
                  key={row.id}
                  role="option"
                  aria-selected={row.id === selected}
                  tabIndex={0}
                  onClick={() => setSelected(row.id)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ")
                      setSelected(row.id);
                  }}
                >
                  <span className="subtle">
                    {when(row.started)} · {row.status}
                    {allChats && row.chatTitle ? " · " + row.chatTitle : ""}
                  </span>
                  <span data-i18n-skip>{row.preview}</span>
                </li>
              ))}
            </ul>
            {status && <p role="status">{status}</p>}
            {description && (
              <p className="subtle" data-i18n-skip>
                {description}
              </p>
            )}
            <div className="bar">
              <button
                type="button"
                disabled={loading}
                onClick={() => setRevision((value) => value + 1)}
              >
                Refresh
              </button>
              <button
                type="button"
                className="danger"
                disabled={loading || !entry || entry.summary.status === "Running"}
                onClick={() => void remove()}
              >
                Delete selected entry
              </button>
            </div>
          </aside>
          <div className="request-history-detail">
            <label>
              Request
              <textarea readOnly value={entry?.prompt ?? ""} rows={4} />
            </label>
            <label>
              Saved response
              <textarea readOnly value={entry?.answer ?? ""} rows={10} />
            </label>
            <label>
              Tool activity
              <textarea
                readOnly
                rows={4}
                value={entry?.toolSummary ?? ""}
                placeholder={entry ? "No tool activity recorded." : ""}
              />
            </label>
            {summary?.chatId &&
              summary.messageId &&
              discussionIds.has(summary.chatId) && (
                <button
                  type="button"
                  onClick={() =>
                    openRequest(summary.chatId!, summary.messageId!)
                  }
                >
                  Open request
                </button>
              )}
          </div>
        </div>
      </section>
    </div>
  );
}
