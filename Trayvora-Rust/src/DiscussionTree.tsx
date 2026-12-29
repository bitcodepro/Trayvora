import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type DragEvent,
} from "react";
import {
  ChevronDown,
  ChevronRight,
  Folder,
  FolderOpen,
  FolderCog,
  MessageSquare,
  Trash2,
} from "lucide-react";
import "./discussion-tree.css";
import { t } from "./i18n";

export type TreeItem = { kind: "folder" | "session"; id: string };
export type FolderLayout = {
  revision: number;
  folders: Record<
    string,
    { name: string; parent: string | null; collapsed: boolean; workspace?: string | null }
  >;
  rooms: Record<string, string>;
};
export type DiscussionTreeProps = {
  attention?:Set<string>; counts?:Record<string,number>;
  rows?: DiscussionRow[];
  activeId?: string | null;
  workspace: (item: TreeItem) => string | null | undefined;
  setWorkspace: (item: TreeItem, reset: boolean) => void;
  searching: boolean;
  select: (id: string) => void;
  create: (folder: string | null) => void;
  renameSession: (id: string) => void;
  exportSession: (id: string) => void;
  deleteSession: (id: string) => void;
  addFolder: (parent: string | null) => void;
  renameFolder: (id: string) => void;
  collapse: (id: string, collapsed: boolean) => void;
  removeFolder: (id: string, recursive: boolean) => void;
  move: (items: TreeItem[], destination: string | null) => void | Promise<void>;
  validateMove: (
    items: TreeItem[],
    destination: string | null,
  ) => Promise<boolean>;
};
export type DiscussionRow = TreeItem & {
  label: string;
  depth: number;
  parent: string | null;
  collapsed: boolean;
  workspace?: string | null;
};
type Row = DiscussionRow;
const EMPTY_ROWS: Row[] = [];
const keyOf = (item: TreeItem) => item.kind + ":" + item.id;
const MIME = "application/x-trayvora-discussions";

export function DiscussionTree(props: DiscussionTreeProps) {
  const [selection, setSelection] = useState<Set<string>>(new Set());
  const [focused, setFocused] = useState<string | null>(null);
  const anchor = useRef<string | null>(null);
  const [menu, setMenu] = useState<{ row: Row; x: number; y: number } | null>(
    null,
  );
  const [dragging, setDragging] = useState<TreeItem[] | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null | undefined>(
    undefined,
  );
  const [error, setError] = useState("");
  const [moving, setMoving] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const rows = props.rows ?? EMPTY_ROWS;
  const visible = new Set(rows.map(keyOf));
  useEffect(() => {
    const close = () => setMenu(null);
    window.addEventListener("pointerdown", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("blur", close);
    };
  }, []);
  useEffect(() => {
    if (!props.rows) return;
    const available = new Set(rows.map(keyOf));
    setSelection((old) => new Set([...old].filter((key) => available.has(key))));
    setFocused((current) => current && !available.has(current) ? (rows[0] ? keyOf(rows[0]) : null) : current);
  }, [props.rows, rows]);

  const focusRow = (row: Row) => {
    setFocused(keyOf(row));
    requestAnimationFrame(() => {
      const target = root.current?.querySelector<HTMLElement>(
        '[data-key="' + keyOf(row) + '"]',
      );
      target?.focus();
      target?.scrollIntoView({ block: "nearest" });
    });
  };
  const choose = (
    row: Row,
    modifiers: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean },
  ) => {
    const key = keyOf(row);
    if (modifiers.shiftKey && anchor.current && visible.has(anchor.current)) {
      const first = rows.findIndex((value) => keyOf(value) === anchor.current);
      const last = rows.findIndex((value) => keyOf(value) === key);
      const range = rows
        .slice(Math.min(first, last), Math.max(first, last) + 1)
        .map(keyOf);
      setSelection(
        (old) =>
          new Set(
            modifiers.ctrlKey || modifiers.metaKey ? [...old, ...range] : range,
          ),
      );
    } else if (modifiers.ctrlKey || modifiers.metaKey) {
      setSelection((old) => {
        const next = new Set(old);
        next.has(key) ? next.delete(key) : next.add(key);
        return next;
      });
      anchor.current = key;
    } else {
      setSelection(new Set([key]));
      anchor.current = key;
    }
    focusRow(row);
  };
  const open = (row: Row) =>
    row.kind === "session"
      ? props.select(row.id)
      : props.collapse(row.id, !row.collapsed);
  const parentFor = (row?: Row) =>
    row?.kind === "folder" ? row.id : (row?.parent ?? null);
  const rename = (row: Row) =>
    row.kind === "folder"
      ? props.renameFolder(row.id)
      : props.renameSession(row.id);
  const keyDown = (event: KeyboardEvent) => {
    const target = (event.target as HTMLElement).closest<HTMLElement>(
      "[data-key]",
    );
    const current = rows.find(
      (row) => keyOf(row) === (target?.dataset.key ?? focused),
    );
    if (event.key === "Escape") {
      setMenu(null);
      setSelection(new Set());
      return;
    }
    if (event.key === "F4") {
      event.preventDefault();
      if (!event.repeat) props.create(parentFor(current));
      return;
    }
    if (event.key === "F7") {
      event.preventDefault();
      if (!event.repeat) props.addFolder(parentFor(current));
      return;
    }
    if (event.key === "Delete" && target && current?.kind === "session" && selection.size <= 1) {
      event.preventDefault();
      if (!event.repeat) props.deleteSession(current.id);
      return;
    }
    if (event.key === "F2" && current) {
      event.preventDefault();
      if (!event.repeat) rename(current);
      return;
    }
    if (event.key === "Enter" && current) {
      event.preventDefault();
      if (!event.repeat) open(current);
      return;
    }
    if (event.key === " " && current && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      if (!event.repeat)
        choose(current, { ctrlKey: true, metaKey: false, shiftKey: false });
      return;
    }
    if (event.key === "ArrowLeft" && current) {
      event.preventDefault();
      if (current.kind === "folder" && !current.collapsed)
        props.collapse(current.id, true);
      else if (current.parent) {
        const parent = rows.find(
          (row) => row.kind === "folder" && row.id === current.parent,
        );
        if (parent) choose(parent, event);
      }
      return;
    }
    if (event.key === "ArrowRight" && current?.kind === "folder") {
      event.preventDefault();
      if (current.collapsed) props.collapse(current.id, false);
      else {
        const child = rows[rows.indexOf(current) + 1];
        if (child && child.depth > current.depth) choose(child, event);
      }
      return;
    }
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    const index = current ? rows.indexOf(current) : -1;
    const next =
      rows[
        Math.max(
          0,
          Math.min(rows.length - 1, index + (event.key === "ArrowUp" ? -1 : 1)),
        )
      ];
    if (!next) return;
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey) focusRow(next);
    else choose(next, event);
  };
  const beginDrag = (event: DragEvent, row: Row) => {
    const items = selection.has(keyOf(row))
      ? rows.filter((value) => selection.has(keyOf(value)))
      : [row];
    const payload = items.map(({ kind, id }) => ({ kind, id }));
    if (!selection.has(keyOf(row))) {
      setSelection(new Set([keyOf(row)]));
      anchor.current = keyOf(row);
    }
    event.dataTransfer.setData(MIME, JSON.stringify(payload));
    event.dataTransfer.effectAllowed = "move";
    setDragging(payload);
    setMenu(null);
  };
  const drop = async (event: DragEvent, destination: string | null) => {
    event.preventDefault();
    event.stopPropagation();
    setDropTarget(undefined);
    const items = dragging;
    setDragging(null);
    if (!items?.length || moving) return;
    setMoving(true);
    setError("");
    try {
      if (await props.validateMove(items, destination))
        await props.move(items, destination);
      else setError("These items cannot be moved to this folder.");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setMoving(false);
    }
  };
  const allowDrop = (event: DragEvent, destination: string | null) => {
    if (!dragging || moving) return;
    event.preventDefault();
    event.stopPropagation();
    event.dataTransfer.dropEffect = "move";
    setDropTarget(destination);
  };
  return (
    <div className="discussion-tree" ref={root} onKeyDown={keyDown}>
      <div
        role="tree"
        aria-label="Discussions"
        aria-multiselectable
        tabIndex={rows.length ? -1 : 0}
      >
        {rows.map((row) => (
          <div
            key={keyOf(row)}
            role="treeitem"
            data-key={keyOf(row)}
            aria-level={row.depth + 1}
            aria-expanded={
              row.kind === "folder"
                ? !row.collapsed || props.searching
                : undefined
            }
            aria-selected={selection.has(keyOf(row))}
            tabIndex={
              focused === keyOf(row) ||
              (!focused && keyOf(row) === keyOf(rows[0]))
                ? 0
                : -1
            }
            title={props.workspace(row) ? row.label + "\n" + props.workspace(row) : row.label}
            draggable={!moving}
            className={
              "discussion-tree-row" +
              (selection.has(keyOf(row)) ? " selected" : "") +
              (props.activeId === row.id ? " active" : "") +
              (dropTarget === row.id && row.kind === "folder"
                ? " drop-target"
                : "")
            }
            style={{ paddingLeft: 7 + row.depth * 16 }}
            onFocus={() => setFocused(keyOf(row))}
            onClick={(event) => {
              choose(row, event);
              if (
                row.kind === "session" &&
                !event.ctrlKey &&
                !event.metaKey &&
                !event.shiftKey
              )
                props.select(row.id);
            }}
            onDoubleClick={(event) => {
              if (row.kind === "folder") {
                event.preventDefault();
                open(row);
              }
            }}
            onContextMenu={(event) => {
              event.preventDefault();
              if (!selection.has(keyOf(row)))
                choose(row, {
                  ctrlKey: false,
                  metaKey: false,
                  shiftKey: false,
                });
              setMenu({
                row,
                x: Math.min(event.clientX, window.innerWidth - 245),
                y: Math.min(event.clientY, window.innerHeight - 340),
              });
            }}
            onDragStart={(event) => beginDrag(event, row)}
            onDragEnd={() => {
              setDragging(null);
              setDropTarget(undefined);
            }}
            onDragOver={(event) =>
              allowDrop(event, row.kind === "folder" ? row.id : row.parent)
            }
            onDrop={(event) =>
              void drop(event, row.kind === "folder" ? row.id : row.parent)
            }
          >
            {row.kind === "folder" ? (
              <>
                <button
                  aria-label={
                    (row.collapsed ? "Expand " : "Collapse ") +
                    row.label
                  }
                  tabIndex={-1}
                  onClick={(event) => {
                    event.stopPropagation();
                    props.collapse(row.id, !row.collapsed);
                  }}
                >
                  {row.collapsed ? (
                    <ChevronRight size={14} />
                  ) : (
                    <ChevronDown size={14} />
                  )}
                </button>
                {row.collapsed ? (
                  <Folder size={15} />
                ) : (
                  <FolderOpen size={15} />
                )}
              </>
            ) : (
              <MessageSquare size={15} />
            )}
            <span className="discussion-tree-name" title={row.label}>{row.label}</span>
            {row.kind==="folder"?<small className="tree-count">{props.counts?.[row.id]??0}</small>:props.attention?.has(row.id)?<i className="tree-attention" title="Needs you"/>:null}
            {props.workspace(row) && (
              <button className="workspace-pin" tabIndex={-1} title={"Change workspace · " + props.workspace(row)}
                aria-label={"Change workspace for " + row.label}
                onClick={event => { event.stopPropagation(); props.setWorkspace(row, false); }}>
                <FolderCog size={14}/>
              </button>
            )}
            <button
              className="discussion-tree-delete"
              title={row.kind === "folder" ? "Folder options" : "Delete chat and files…"}
              aria-label={(row.kind === "folder" ? "Folder options for " : "Delete chat and files for ") + row.label}
              tabIndex={-1}
              onClick={(event) => {
                event.stopPropagation();
                if (row.kind === "session") props.deleteSession(row.id);
                else
                  setMenu({
                    row,
                    x: Math.min(event.clientX, window.innerWidth - 245),
                    y: Math.min(event.clientY, window.innerHeight - 340),
                  });
              }}
            >
              <Trash2 size={13} />
            </button>
          </div>
        ))}
      </div>
      {dragging && (
        <div
          className={
            "discussion-root-drop" + (dropTarget === null ? " drop-target" : "")
          }
          onDragOver={(event) => allowDrop(event, null)}
          onDrop={(event) => void drop(event, null)}
        >
          Move outside folders
        </div>
      )}
      {!rows.length && (
        <p className="subtle discussion-tree-empty">
          {!props.rows ? "Loading discussions…" : props.searching ? "No matching discussions." : "No discussions yet."}
        </p>
      )}
      {moving && (
        <p role="status" className="subtle">
          Moving selection…
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {menu && (
        <div
          className="discussion-tree-menu"
          role="menu"
          style={{ left: Math.max(0, menu.x), top: Math.max(0, menu.y) }}
          onPointerDown={(event) => event.stopPropagation()}
          onKeyDown={(event) => {
            event.stopPropagation();
            if (event.key === "Escape") setMenu(null);
          }}
        >
          <button
            autoFocus
            role="menuitem"
            onClick={() => {
              rename(menu.row);
              setMenu(null);
            }}
          >
            Rename <span>F2</span>
          </button>
          <button
            role="menuitem"
            onClick={() => {
              props.create(parentFor(menu.row));
              setMenu(null);
            }}
          >
            New discussion <span>F4</span>
          </button>
          <button
            role="menuitem"
            onClick={() => {
              props.addFolder(parentFor(menu.row));
              setMenu(null);
            }}
          >
            New folder <span>F7</span>
          </button>
          <button role="menuitem" onClick={() => { props.setWorkspace(menu.row, false); setMenu(null); }}>
            <FolderCog size={14}/> {props.workspace(menu.row) ? "Change workspace…" : "Set workspace…"}
          </button>
          {props.workspace(menu.row) && (
            <button role="menuitem" onClick={() => { props.setWorkspace(menu.row, true); setMenu(null); }}>
              Reset to inherited workspace
            </button>
          )}
          {menu.row.kind === "session" && (
            <button
              role="menuitem"
              onClick={() => {
                props.exportSession(menu.row.id);
                setMenu(null);
              }}
            >
              Export Markdown…
            </button>
          )}
          {menu.row.kind === "folder" ? (
            <>
              <button
                role="menuitem"
                onClick={() => {
                  props.removeFolder(menu.row.id, false);
                  setMenu(null);
                }}
              >
                Remove folder only
              </button>
              <button
                role="menuitem"
                className="danger"
                onClick={() => {
                  props.removeFolder(menu.row.id, true);
                  setMenu(null);
                }}
              >
                Delete folder and contents…
              </button>
            </>
          ) : (
            <button
              role="menuitem"
              className="danger"
              onClick={() => {
                props.deleteSession(menu.row.id);
                setMenu(null);
              }}
            >
              Delete chat and files… <span>Del</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
}
