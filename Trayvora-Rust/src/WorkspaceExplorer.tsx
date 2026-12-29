import { createContext, useContext, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  File,
  FileSearch,
  Folder,
  FolderOpen,
  GitBranch,
  GitBranchPlus,
  GitCompareArrows,
  Plus,
  RefreshCw,
} from "lucide-react";
import "./workspace-explorer.css";

export type WorkspaceRoot = {
  id: string;
  path: string;
  label: string;
  source: string;
};
export const ChangeContext = createContext<{
  root?: string;
  inherited: boolean;
  files: {path:string; added:number; removed:number}[];
  selected?: string;
  onSelect:(path:string)=>void;
} | null>(null);
export function FileBadge({path}:{path:string}){
  const extension=path.split(".").pop()?.toUpperCase();
  if(extension && ["TS","JS","TSX","JSX","CS","RS","GO","PY","C","H","CPP","CSS","SQL","MD"].includes(extension)){
    return <span className="sc-badge" aria-hidden="true">{extension}</span>
  }
  return <File size={15}/>
}
export type WorkspaceExplorerProps = {
  sessionId: string | null;
  visible: boolean;
  revision?: string;
  pending?: boolean;
  refreshRoots?: () => void;
  roots: WorkspaceRoot[];
  chooseFolder: () => void;
  chooseFile?: () => void;
  removeFolder?: (rootId: string) => void;
  onOpen: (rootId: string, path: string, showDiff?: boolean) => void;
};
type Entry = {
  name: string;
  path: string;
  directory: boolean;
  size: number;
  status?: string | null;
};
type Listing = { entries: Entry[]; warnings: string[]; truncated: boolean };
type Node = { rootId: string; relative: string };
type Cached = { loading: boolean; data?: Listing; error?: string };
const nodeKey = (node: Node) => JSON.stringify([node.rootId, node.relative]);

export function WorkspaceExplorer({
  sessionId,
  roots,
  visible,
  revision,
  pending,
  refreshRoots,
  chooseFolder,
  chooseFile,
  removeFolder,
  onOpen,
}: WorkspaceExplorerProps) {
  const review = useContext(ChangeContext);
  const [onlyChanges, setOnlyChanges] = useState(false);
  const [cache, setCache] = useState<Record<string, Cached>>({});
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [refresh, setRefresh] = useState(0);
  const [rootNotes, setRootNotes] = useState<
    Record<string, { text: string; error?: boolean; busy?: boolean }>
  >({});
  const scopes = useRef(new Map<string, Set<string>>());
  const knownRoots = useRef(new Map<string, Set<string>>());
  const cacheScope = useRef("");
  const lastExplicitRefresh = useRef(0);
  const scope = sessionId ?? "";
  const rootSignature = JSON.stringify(
    roots.map((root) => [root.id, root.path]),
  );
  const liveScope = useRef("");
  const generation = useRef(0);
  const requests = useRef(new Map<string, number>());
  const cacheRef = useRef(cache);
  cacheRef.current = cache;
  const dataScope = JSON.stringify([scope, rootSignature, onlyChanges]);
  const token = JSON.stringify([
    dataScope,
    revision,
    visible,
    pending,
    refresh,
  ]);
  liveScope.current = token;
  const rootNodes = roots.map((root) => ({ rootId: root.id, relative: "" }));

  async function load(node: Node, force = false, refreshListing = false) {
    if (!sessionId || !visible || pending) return;
    const key = nodeKey(node);
    if (!force && cacheRef.current[key]) return;
    const captured = token;
    const version = ++generation.current;
    requests.current.set(key, version);
    setCache((previous) => ({
      ...previous,
      [key]: { ...previous[key], loading: true, error: undefined },
    }));
    try {
      const data = await invoke<Listing>("explorer_files", {
        id: sessionId,
        rootId: node.rootId,
        relative: node.relative,
        onlyChanges,
        refresh: refreshListing,
      });
      if (
        liveScope.current !== captured ||
        requests.current.get(key) !== version
      )
        return;
      setCache((previous) => ({
        ...previous,
        [key]: { data, loading: false },
      }));
    } catch (reason) {
      if (
        liveScope.current !== captured ||
        requests.current.get(key) !== version
      )
        return;
      setCache((previous) => ({
        ...previous,
        [key]: { loading: false, error: String(reason) },
      }));
    }
  }

  useEffect(() => {
    if (!visible || pending) return;
    const saved = scopes.current.get(scope);
    const restored = new Set(saved ?? []);
    const known = knownRoots.current.get(scope) ?? new Set<string>();
    for (const node of rootNodes) {
      const key = nodeKey(node);
      if (!known.has(key)) restored.add(key);
      known.add(key);
    }
    knownRoots.current.set(scope, known);
    scopes.current.set(scope, restored);
    setExpanded(restored);
    if (cacheScope.current !== dataScope) {
      cacheScope.current = dataScope;
      setCache({});
      cacheRef.current = {};
    }
    requests.current.clear();
    const explicitRefresh = refresh !== lastExplicitRefresh.current;
    lastExplicitRefresh.current = refresh;
    const nodes = new Map(rootNodes.map((node) => [nodeKey(node), node]));
    for (const key of restored) {
      try {
        const [rootId, relative] = JSON.parse(key) as [string, string];
        if (roots.some((root) => root.id === rootId))
          nodes.set(key, { rootId, relative });
      } catch {
        /* Ignore obsolete expansion state. */
      }
    }
    for (const node of nodes.values()) void load(node, true, explicitRefresh);
  }, [token]);

  useEffect(() => {
    setRootNotes({});
  }, [scope]);

  // Refresh after files or Git metadata change on disk.
  useEffect(() => {
    if (!sessionId || !visible || pending || !roots.length) return;
    let disposed = false;
    let last = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const bump = () => {
      timer = undefined;
      last = Date.now();
      if (!disposed) setRefresh((value) => value + 1);
    };
    const stop = listen<{ sessionId: string }>("explorer-changed", (event) => {
      if (disposed || event.payload.sessionId !== sessionId || timer) return;
      timer = setTimeout(bump, Math.max(0, last + 1500 - Date.now()));
    });
    const owner = crypto.randomUUID();
    void invoke("watch_explorer", { id: sessionId, owner }).catch(() => {
      /* The Refresh button still works without a watcher. */
    });
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
      void stop.then((unlisten) => unlisten());
      void invoke("unwatch_explorer", { owner }).catch(() => {});
    };
  }, [sessionId, visible, pending, rootSignature]);

  async function rootAction(
    rootId: string,
    command:
      | "open_workspace_folder"
      | "workspace_git_head"
      | "initialize_workspace_git",
  ) {
    if (!sessionId) return;
    const captured = scope;
    setRootNotes((previous) => ({
      ...previous,
      [rootId]: { text: "Working…", busy: true },
    }));
    try {
      const text = await invoke<string | null>(command, {
        id: sessionId,
        rootId,
      });
      if (captured !== scope) return;
      setRootNotes((previous) => ({
        ...previous,
        [rootId]: {
          text:
            command === "open_workspace_folder"
              ? "Opened in File Explorer."
              : command === "initialize_workspace_git"
                ? "Git repository created.\n" + (text ?? "")
                : (text ?? ""),
        },
      }));
      if (command === "initialize_workspace_git")
        setRefresh((value) => value + 1);
    } catch (reason) {
      if (captured !== scope) return;
      setRootNotes((previous) => ({
        ...previous,
        [rootId]: { text: String(reason), error: true },
      }));
    }
  }

  function toggle(node: Node) {
    const key = nodeKey(node);
    const next = new Set(expanded);
    if (next.has(key)) next.delete(key);
    else {
      next.add(key);
      void load(node);
    }
    scopes.current.set(scope, next);
    setExpanded(next);
  }

  function keyDown(event: KeyboardEvent, node: Node, open: boolean) {
    if (event.key === "ArrowRight" && !open) {
      event.preventDefault();
      toggle(node);
    } else if (event.key === "ArrowLeft" && open) {
      event.preventDefault();
      toggle(node);
    }
  }

  function warnings(listing?: Listing) {
    if (!listing?.warnings.length && !listing?.truncated) return null;
    return (
      <div className="workspace-warnings" role="status">
        {listing?.warnings.map((warning, index) => (
          <p key={index}>{warning}</p>
        ))}
        {listing?.truncated && (
          <p>Some files are omitted. Open a subfolder to narrow the view.</p>
        )}
      </div>
    );
  }

  function children(node: Node, depth: number, ancestors: Set<string>) {
    const key = nodeKey(node);
    const listing = cache[key];
    if (!listing) return null;
    return (
      <>
        {listing.loading && !listing.data && (
          <p
            className="workspace-node-status"
            role="status"
            style={{ paddingLeft: 12 + depth * 15 }}
          >
            Loading…
          </p>
        )}
        {listing.error && (
          <div className="workspace-node-error" role="alert">
            <p>{listing.error}</p>
            <button onClick={() => void load(node, true, true)}>Retry</button>
          </div>
        )}
        {listing.data?.entries.map((entry) => {
          const child = { rootId: node.rootId, relative: entry.path };
          const change= !entry.directory && review?.root===node.rootId ? review.files.find(file=>file.path===entry.path):undefined;
          const childKey = nodeKey(child);
          if (ancestors.has(childKey)) return null;
          const open = expanded.has(childKey);
          const nextAncestors = new Set(ancestors);
          nextAncestors.add(childKey);
          return (
            <div role="none" key={childKey}>
              <div
                className="workspace-entry"
                data-selected={!!change && change.path===review?.selected}
                onFocus={()=>{if(change)review?.onSelect(change.path)}}
                role="treeitem"
                aria-level={depth + 1}
                aria-expanded={entry.directory ? open : undefined}
                title={entry.path}
                style={{ paddingLeft: 5 + depth * 15 }}
              >
                <button
                  className="workspace-entry-main"
                  onClick={() =>
                    entry.directory
                      ? toggle(child)
                      : onOpen(
                          node.rootId,
                          entry.path,
                          Boolean(entry.status?.includes("D")),
                        )
                  }
                  onKeyDown={(event) => {
                    if (entry.directory) keyDown(event, child, open);
                  }}
                  aria-label={
                    entry.directory
                      ? (open ? "Collapse " : "Expand ") + entry.name
                      : "Open " + entry.name
                  }
                >
                  {entry.directory ? (
                    <>
                      {open ? (
                        <ChevronDown size={13} />
                      ) : (
                        <ChevronRight size={13} />
                      )}
                      <Folder size={15} />
                    </>
                  ) : (
                    <>
                      <span className="workspace-chevron-space" />
                      <FileBadge path={entry.path} />
                    </>
                  )}
                  <span className="workspace-entry-label">{entry.name}</span>
                  {change ? <span className="sc-stats"><span>+{change.added}</span><span>-{change.removed}</span></span> : entry.status && (
                    <span
                      className="workspace-file-status"
                      aria-label={"Git status " + entry.status}
                    >
                      {entry.status}
                    </span>
                  )}
                </button>
                {!entry.directory && entry.status && (
                  <button
                    className="workspace-diff-action"
                    title={"View diff for " + entry.name}
                    aria-label={"View diff for " + entry.name}
                    onClick={() => onOpen(node.rootId, entry.path, true)}
                  >
                    <GitCompareArrows size={14} />
                  </button>
                )}
              </div>
              {entry.directory && open && (
                <div role="group">
                  {children(child, depth + 1, nextAncestors)}
                </div>
              )}
            </div>
          );
        })}
        {listing.data && !listing.loading && !listing.data.entries.length && (
          <p
            className="workspace-node-status"
            style={{ paddingLeft: 12 + depth * 15 }}
          >
            {onlyChanges ? "No changed files here." : "Empty folder."}
          </p>
        )}
        {warnings(listing.data)}
      </>
    );
  }

  return (
    <div className="workspace-explorer">
      <div className="workspace-actions">
        <div className="workspace-actions-row">
          <span className="subtle">Workspace</span>
          <div className="spacer" />
          <button
            title="Add workspace folder"
            aria-label="Add workspace folder"
            onClick={chooseFolder}
          >
            <Plus size={16} />
          </button>
          {chooseFile && (
            <button
              title="Choose file… (open any local text file read-only)"
              aria-label="Choose a local file to preview"
              onClick={chooseFile}
            >
              <FileSearch size={15} />
            </button>
          )}
          <button
            disabled={!sessionId || !roots.length}
            title="Refresh workspace"
            aria-label="Refresh workspace"
            onClick={() => {
              refreshRoots?.();
              setRefresh((value) => value + 1);
            }}
          >
            <RefreshCw size={15} />
          </button>
        </div>
        <label className="workspace-changes">
          <input
            type="checkbox"
            checked={onlyChanges}
            onChange={(event) => setOnlyChanges(event.target.checked)}
          />
          Show only changes
        </label>
      </div>
      {pending && (
        <p role="status" className="workspace-node-status">
          Loading workspace folders…
        </p>
      )}
      {!pending && !roots.length && (
        <div className="workspace-empty">
          <FolderOpen size={26} />
          <p>Add a workspace folder to browse the files for this discussion.</p>
          <button onClick={chooseFolder}>
            <Plus size={15} />
            Add folder
          </button>
        </div>
      )}
      <div role="tree" aria-label="Workspace files" className="workspace-tree">
        {roots.map((root) => {
          const node = { rootId: root.id, relative: "" };
          const key = nodeKey(node);
          const open = expanded.has(key);
          return (
            <div key={root.id} role="none" className="workspace-root">
              <div
                role="treeitem"
                className="workspace-root-heading"
                aria-level={1}
                aria-expanded={open}
                title={root.path}
              >
                <button
                  className="workspace-root-button"
                  aria-label={(open ? "Collapse " : "Expand ") + root.label}
                  onClick={() => toggle(node)}
                  onKeyDown={(event) => keyDown(event, node, open)}
                >
                  {open ? (
                    <ChevronDown size={14} />
                  ) : (
                    <ChevronRight size={14} />
                  )}
                  <FolderOpen size={16} />
                  <strong>{root.label}</strong>
                  {root.id===review?.root && <small>{review.inherited?"Inherited":"Session"}</small>}
                </button>
                <button
                  className="workspace-root-action"
                  aria-label={"Open " + root.label + " in File Explorer"}
                  title="Open in File Explorer"
                  disabled={rootNotes[root.id]?.busy}
                  onClick={() => void rootAction(root.id, "open_workspace_folder")}
                >
                  <ExternalLink size={13} />
                </button>
                <button
                  className="workspace-root-action"
                  aria-label={"Read Git branch and HEAD of " + root.label}
                  title="Read Git branch and HEAD"
                  disabled={rootNotes[root.id]?.busy}
                  onClick={() => void rootAction(root.id, "workspace_git_head")}
                >
                  <GitBranch size={13} />
                </button>
                {!onlyChanges &&
                  cache[key]?.data &&
                  !cache[key]?.loading &&
                  cache[key]?.data?.entries.length === 0 &&
                  !cache[key]?.data?.truncated && (
                    <button
                      className="workspace-root-action"
                      aria-label={"Initialize Git in " + root.label}
                      title="Initialize Git in this empty folder"
                      disabled={rootNotes[root.id]?.busy}
                      onClick={() =>
                        void rootAction(root.id, "initialize_workspace_git")
                      }
                    >
                      <GitBranchPlus size={13} />
                    </button>
                  )}
                {root.source === "additional" && removeFolder && (
                  <button
                    className="workspace-remove"
                    aria-label={"Remove workspace folder " + root.label}
                    title={"Remove workspace folder " + root.label}
                    onClick={() => removeFolder(root.id)}
                  >
                    ×
                  </button>
                )}
              </div>
              {rootNotes[root.id] && (
                <div
                  className={
                    "workspace-root-note" +
                    (rootNotes[root.id].error ? " is-error" : "")
                  }
                  role={rootNotes[root.id].error ? "alert" : "status"}
                >
                  <span>{rootNotes[root.id].text}</span>
                  {!rootNotes[root.id].busy && (
                    <button
                      aria-label="Dismiss"
                      onClick={() =>
                        setRootNotes((previous) => {
                          const next = { ...previous };
                          delete next[root.id];
                          return next;
                        })
                      }
                    >
                      ×
                    </button>
                  )}
                </div>
              )}
              {open && (
                <div role="group">{children(node, 1, new Set([key]))}</div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
