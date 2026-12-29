import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Files, RefreshCw, Trash2 } from "lucide-react";
import type { FolderLayout, TreeItem } from "./DiscussionTree";
import { WorkDialog } from "./WorkflowPlan";
import "./DeleteChatDialog.css";

type Preview = {
  root: string;
  title: string;
  revision: number;
  rooms: string[];
  folders: string[];
  usage: { files: number; bytes: number } | null;
};

export type DiscussionDeletion = {
  layout: FolderLayout;
  deleted: string[];
  warning?: string | null;
  pendingCleanup: number;
};

function size(bytes: number) {
  const unit = bytes < 1024 ? 0 : Math.min(3, Math.floor(Math.log2(bytes) / 10));
  return (bytes / 1024 ** unit).toLocaleString("en", { maximumFractionDigits: 1 }) +
    " " + ["B", "KB", "MB", "GB"][unit];
}

function count(value: number, name: string) {
  return value.toLocaleString("en") + " " + name + (value === 1 ? "" : "s");
}

export function DeleteChatDialog({ target, close, onDeleted }: {
  target: TreeItem;
  close: () => void;
  onDeleted: (result: DiscussionDeletion) => void;
}) {
  const [preview, setPreview] = useState<Preview | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const submitting = useRef(false);
  const cancel = useRef<HTMLButtonElement>(null);
  const folder = target.kind === "folder";
  const action = folder ? "Delete folder and contents" : "Delete chat and files";

  useEffect(() => {
    let live = true;
    cancel.current?.focus();
    invoke<Preview>("plan_discussion_deletion", { id: target.id, kind: target.kind })
      .then(result => { if (live) setPreview(result); })
      .catch(reason => { if (live) setError(String(reason)); });
    return () => { live = false; };
  }, [target.id, target.kind]);

  async function submit() {
    if (!preview || preview.root !== target.id || submitting.current) return;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      const result = folder
        ? await invoke<DiscussionDeletion>("delete_discussion_subtree", {
            id: target.id, revision: preview.revision,
          })
        : await invoke<DiscussionDeletion>("delete_session", { id: target.id });
      onDeleted(result);
      close();
    } catch (reason) {
      setError(String(reason));
      submitting.current = false;
      setBusy(false);
    }
  }

  return <WorkDialog title={action + "?"} close={() => { if (!submitting.current) close(); }}>
    {preview ? <>
      <div className="delete-chat-scope">
        <Files size={20} aria-hidden/>
        <div>
          <strong>{preview.title || (folder ? "Untitled folder" : "New discussion")}</strong>
          {folder && <small>{count(preview.folders.length, "folder")} · {count(preview.rooms.length, "chat")}</small>}
          <small>{preview.usage
            ? count(preview.usage.files, "local attachment") + " · " + size(preview.usage.bytes)
            : "Attachment size unavailable"}</small>
        </div>
      </div>
      <p>{folder ? "This removes the folder, all subfolders and their chats" : "This removes the chat"}, including messages, drafts, request history, local attachment copies and review snapshots. <strong>This cannot be undone.</strong></p>
      <p>Original files, workspace files and chat history in Codex and Claude stay intact.</p>
    </> : !error && <p role="status">Checking attachments…</p>}
    {error && <div role="alert">{error}</div>}
    <footer>
      <button ref={cancel} disabled={busy} onClick={close}>Cancel</button>
      <button className="delete-chat-confirm" disabled={!preview || busy} onClick={() => void submit()}>
        <Trash2 size={15}/>{busy ? "Deleting…" : action}
      </button>
    </footer>
  </WorkDialog>;
}

// Remount after each deletion. Ignore any older retry response from before that deletion.
export function FileCleanupNotice({ initial }: { initial?: number }) {
  const [pending, setPending] = useState(initial ?? 0);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (initial === 0) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function retry() {
      setBusy(true);
      try {
        const count = await invoke<number>("retry_discussion_cleanup");
        if (!live) return;
        setError("");
        setPending(count);
        if (!count) return;
      } catch (reason) {
        if (!live) return;
        setError(String(reason));
      } finally {
        if (live) setBusy(false);
      }
      timer = setTimeout(retry, 30000);
    }
    if (initial && !attempt) timer = setTimeout(retry, 5000);
    else void retry();
    return () => { live = false; clearTimeout(timer); };
  }, [initial, attempt]);
  if (!pending && !error) return null;
  return <div role="status" className="chat-cleanup-notice">
    <span>{error || ("Cleanup pending for " + count(pending, "deleted chat") + ". Trayvora will retry removing local files and request history automatically.")}</span>
    <button disabled={busy} onClick={() => setAttempt(value => value + 1)}>
      <RefreshCw size={14}/>Retry cleanup
    </button>
  </div>;
}
