import { useEffect, useRef, useState } from "react";
import "./code-preview.css";

export interface PreviewRow {
  kind: "source" | "context" | "added" | "removed" | "hunk" | "meta";
  text: string;
  tokens: { text: string; kind: string }[];
  oldLine?: number | null;
  newLine?: number | null;
}
export interface PreviewSplit {
  left?: PreviewRow | null;
  right?: PreviewRow | null;
}
export interface PreviewSnapshot {
  id: string;
  path: string;
  language: string;
  truncated: boolean;
  line_endings_changed?: boolean;
  rows: PreviewRow[];
  split: PreviewSplit[];
  folds: { start: number; end: number }[];
  /** Absolute number of the first displayed line; pages of large files start later. */
  firstLine?: number;
  paged?: boolean;
  hasMore?: boolean;
  focusLine?: number;
}
export interface PreviewSelection {
  side: "source" | "unified" | "left" | "right";
  startRow: number;
  startOffset: number;
  endRow: number;
  endOffset: number;
}
export interface CodePreviewProps {
  snapshot: PreviewSnapshot;
  mode: "source" | "unified" | "split";
  onAsk: (
    selection: PreviewSelection,
    action: "draft" | "what" | "how",
  ) => void;
  askDisabled?: boolean;
  review?: boolean;
  initialLine?: number;
  onSelection?: (selection:PreviewSelection|null)=>void;
  /** Loads the page containing a line that is outside the displayed page. */
  onLoadLine?: (line: number) => void;
}

export default function CodePreview({
  snapshot,
  mode,
  onAsk,
  askDisabled = false,
  review, initialLine, onSelection,
  onLoadLine,
}: CodePreviewProps) {
  const firstLine = snapshot.firstLine ?? 1;
  const container = useRef<HTMLDivElement>(null);
  const [selection, setSelection] = useState<PreviewSelection | null>(null);
  const [collapsed, setCollapsed] = useState<Set<number>>(new Set());
  const [lineInput, setLineInput] = useState("");
  const [lineNotice, setLineNotice] = useState("");
  const [navigation, setNavigation] = useState<{
    row: number;
    side: PreviewSelection["side"];
    serial: number;
  } | null>(null);
  useEffect(() => {
    if (!navigation) return;
    const target = container.current?.querySelector<HTMLElement>(
      '[data-preview-code][data-side="' +
        navigation.side +
        '"][data-row="' +
        navigation.row +
        '"]',
    );
    target?.scrollIntoView({ block: "center", inline: "nearest" });
    target?.focus({ preventScroll: true });
  }, [navigation]);
  useEffect(() => {
    setSelection(null);
    setCollapsed(new Set());
    setLineInput("");
    const focus = mode === "source" ? snapshot.focusLine : undefined;
    const row = focus ? focus - firstLine : -1;
    if (focus && snapshot.paged && row >= 0 && row < snapshot.rows.length) {
      setLineNotice("Line " + focus);
      setNavigation({ row, side: "source", serial: 1 });
    } else {
      setLineNotice("");
      setNavigation(null);
    }
  }, [snapshot.id, mode]);

  useEffect(() => {onSelection?.(selection)},[selection,onSelection]);
  useEffect(() => {
    if(initialLine) locate(initialLine);
  }, [initialLine, snapshot.id, mode]);

  function endpoint(node: Node | null, offset: number) {
    const element = node instanceof Element ? node : node?.parentElement;
    const code = element?.closest<HTMLElement>("[data-preview-code]");
    if (!code || !container.current?.contains(code) || !node) return null;
    const range = document.createRange();
    range.selectNodeContents(code);
    try {
      range.setEnd(node, offset);
    } catch {
      return null;
    }
    return {
      side: code.dataset.side as PreviewSelection["side"],
      row: Number(code.dataset.row),
      offset: Math.min(range.toString().length, Number(code.dataset.length)),
    };
  }
  function readSelection() {
    const current = window.getSelection();
    if (!current) return null;
    const a = endpoint(current.anchorNode, current.anchorOffset),
      b = endpoint(current.focusNode, current.focusOffset);
    if (!a || !b || a.side !== b.side) return null;
    const [start, end] =
      a.row < b.row || (a.row === b.row && a.offset <= b.offset)
        ? [a, b]
        : [b, a];
    return {
      side: start.side,
      startRow: start.row,
      startOffset: start.offset,
      endRow: end.row,
      endOffset: end.offset,
    } satisfies PreviewSelection;
  }
  function capture(event: React.MouseEvent<HTMLDivElement>) {
    const target =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>("[data-preview-code]")
        : null;
    const result = readSelection();
    const targetRow = Number(target?.dataset.row);
    const blankCaret =
      target?.dataset.length === "0" &&
      (!result ||
        window.getSelection()?.isCollapsed ||
        (result.startRow !== targetRow && result.endRow !== targetRow));
    if (result && !blankCaret) {
      setSelection(result);
      return;
    }
    if (target) {
      setSelection({
        side: target.dataset.side as PreviewSelection["side"],
        startRow: Number(target.dataset.row),
        endRow: Number(target.dataset.row),
        startOffset: 0,
        endOffset: 0,
      });
    } else {
      setSelection(null);
    }
  }
  function ask(action: "draft" | "what" | "how") {
    if (selection && !askDisabled) onAsk(selection, action);
  }
  const folds = snapshot.folds
    .map((f) => ({ start: f.start - 1, end: f.end - 1 }))
    .filter(
      (f) => f.start >= 0 && f.end > f.start && f.end < snapshot.rows.length,
    );
  const foldByStart = new Map(folds.map((fold) => [fold.start, fold]));
  const hiddenRows = new Int32Array(snapshot.rows.length + 1);
  if (mode === "source") {
    for (const index of collapsed) {
      const fold = foldByStart.get(index);
      if (fold) {
        hiddenRows[fold.start + 1]++;
        hiddenRows[fold.end + 1]--;
      }
    }
    for (let index = 1; index < hiddenRows.length; index++)
      hiddenRows[index] += hiddenRows[index - 1];
  }
  function changeAllFolds(collapse: boolean) {
    setSelection(null);
    setNavigation(null);
    window.getSelection()?.removeAllRanges();
    setCollapsed(
      collapse ? new Set(folds.map((fold) => fold.start)) : new Set(),
    );
  }
  function goToLine(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    locate(Number(lineInput));
  }
  function locate(line:number) {
    if (!Number.isSafeInteger(line) || line < 1) {
      setLineNotice("Enter a positive line number.");
      return;
    }
    let row = -1;
    let side: PreviewSelection["side"] = mode === "split" ? "right" : mode;
    if (mode === "split") {
      side = "right";
      row = snapshot.split.findIndex((pair) => pair.right?.newLine === line);
      if (row < 0) {
        side = "left";
        row = snapshot.split.findIndex((pair) => pair.left?.oldLine === line);
      }
    } else {
      row = snapshot.rows.findIndex(
        (item, index) =>
          (item.newLine ??
            (mode === "source" ? firstLine + index : undefined)) ===
          line,
      );
      if (row < 0 && mode === "unified")
        row = snapshot.rows.findIndex((item) => item.oldLine === line);
    }
    if (row < 0) {
      if (mode === "source" && snapshot.paged && onLoadLine) {
        setLineNotice("Loading line " + line + "…");
        onLoadLine(line);
        return;
      }
      setLineNotice("That line is outside the displayed preview.");
      return;
    }
    setCollapsed(
      (previous) =>
        new Set(
          [...previous].filter((start) => {
            const fold = foldByStart.get(start);
            return !fold || row <= fold.start || row > fold.end;
          }),
        ),
    );
    setSelection(null);
    window.getSelection()?.removeAllRanges();
    setLineNotice("Line " + line);
    setNavigation((previous) => ({
      row,
      side,
      serial: (previous?.serial ?? 0) + 1,
    }));
  }
  function code(
    row: PreviewRow | undefined | null,
    index: number,
    side: PreviewSelection["side"],
  ) {
    if (!row)
      return (
        <div
          className="code-preview-row code-preview-missing"
          key={index}
          aria-hidden="true"
        >
          <span className="code-preview-gutter" />
          <span className="code-preview-code"> </span>
        </div>
      );
    const fold = side === "source" ? foldByStart.get(index) : undefined;
    const tokens = row.tokens.length
      ? row.tokens
      : [{ text: row.text, kind: "plain" }];
    return (
      <div className={"code-preview-row code-preview-" + row.kind} key={index}>
        <span className="code-preview-gutter" aria-hidden="true">
          {side === "unified" ? (
            <>
              <span>{row.oldLine ?? ""}</span>
              <span>{row.newLine ?? ""}</span>
            </>
          ) : (
            <span>
              {side === "left"
                ? row.oldLine
                : (row.newLine ??
                  row.oldLine ??
                  (row.kind === "source" ? firstLine + index : ""))}
            </span>
          )}
          {fold ? (
            <button
              type="button"
              className="code-preview-fold"
              aria-label={
                (collapsed.has(index) ? "Expand" : "Collapse") +
                " code block at line " +
                (firstLine + index)
              }
              aria-expanded={!collapsed.has(index)}
              onClick={() => {
                setSelection(null);
                window.getSelection()?.removeAllRanges();
                setCollapsed((previous) => {
                  const next = new Set(previous);
                  next.has(index) ? next.delete(index) : next.add(index);
                  return next;
                });
              }}
            >
              {collapsed.has(index) ? "›" : "⌄"}
            </button>
          ) : (
            <span className="code-preview-fold-space" />
          )}
          {side !== "source" && (
            <span className="code-preview-marker">
              {row.kind === "added" ? "+" : row.kind === "removed" ? "−" : ""}
            </span>
          )}
        </span>
        <span
          className="code-preview-code"
          tabIndex={-1}
          data-navigation={
            navigation?.row === index && navigation.side === side
              ? "true"
              : undefined
          }
          data-preview-code=""
          data-side={side}
          data-row={index}
          data-length={row.text.length}
        >
          {tokens.map((token, i) => (
            <span
              key={i}
              className={
                "code-preview-token-" +
                token.kind.replace(/[^a-zA-Z0-9_-]/g, "")
              }
            >
              {token.text}
            </span>
          ))}
        </span>
        {fold && collapsed.has(index) && (
          <span className="code-preview-fold-summary" aria-hidden="true">
            {" "}
            … {fold.end - fold.start} lines
          </span>
        )}
      </div>
    );
  }
  return (
    <section
      className="code-preview"
      aria-label={"Read-only " + mode + " preview of " + snapshot.path}
    >
      {!review && <div className="code-preview-actions">
        <span className="code-preview-language">
          {snapshot.language || "Plain text"} · Read only
        </span>
        <div>
          <button
            type="button"
            disabled={askDisabled || !selection}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => ask("draft")}
          >
            Ask
          </button>
          <button
            type="button"
            disabled={askDisabled || !selection}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => ask("what")}
          >
            What is it?
          </button>
          <button
            type="button"
            disabled={askDisabled || !selection}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => ask("how")}
          >
            How does it work?
          </button>
        </div>
      </div>}
      <div className="code-preview-navigation">
        <form onSubmit={goToLine} aria-label="Go to file line">
          <label>
            Go to line
            <input
              aria-label="File line number"
              inputMode="numeric"
              pattern="[0-9]+"
              value={lineInput}
              onChange={(event) => setLineInput(event.target.value)}
              placeholder="Line"
            />
          </label>
          <button type="submit">Go</button>
        </form>
        {mode === "source" && (
          <div>
            <button
              type="button"
              aria-label="Expand all code blocks"
              disabled={collapsed.size === 0}
              onClick={() => changeAllFolds(false)}
            >
              Expand all
            </button>
            <button
              type="button"
              aria-label="Collapse all code blocks"
              disabled={
                folds.length === 0 ||
                folds.every((fold) => collapsed.has(fold.start))
              }
              onClick={() => changeAllFolds(true)}
            >
              Collapse all
            </button>
          </div>
        )}
        {mode === "source" && snapshot.paged && onLoadLine && (
          <div>
            <button
              type="button"
              disabled={firstLine <= 1}
              onClick={() =>
                onLoadLine(
                  Math.max(1, firstLine - snapshot.rows.length) +
                    (firstLine - snapshot.rows.length > 1 ? 35 : 0),
                )
              }
            >
              Previous lines
            </button>
            <span className="subtle">
              Lines {firstLine}–{firstLine + snapshot.rows.length - 1}
            </span>
            <button
              type="button"
              disabled={!snapshot.hasMore}
              onClick={() => onLoadLine(firstLine + snapshot.rows.length + 35)}
            >
              Next lines
            </button>
          </div>
        )}
        <span role="status" aria-live="polite">
          {lineNotice}
        </span>
      </div>
      <div
        className="code-preview-scroll"
        ref={container}
        onMouseUp={capture}
        onKeyUp={() => setSelection(readSelection())}
        tabIndex={0}
        aria-label="Selectable file contents"
      >
        {mode === "split" ? (
          <div className="code-preview-split">
            <div className="code-preview-pane">
              <div className="code-preview-pane-heading">{review?"Before":"Base"}</div>
              {snapshot.split.map((row, index) =>
                code(row.left, index, "left"),
              )}
            </div>
            <div className="code-preview-pane">
              <div className="code-preview-pane-heading">{review?"After":"On disk"}</div>
              {snapshot.split.map((row, index) =>
                code(row.right, index, "right"),
              )}
            </div>
          </div>
        ) : (
          <div className="code-preview-lines">
            {snapshot.rows.map((row, index) =>
              mode === "source" && hiddenRows[index] > 0
                ? null
                : code(row, index, mode),
            )}
          </div>
        )}
        {(mode === "split" ? snapshot.split.length : snapshot.rows.length) ===
          0 && <p className="code-preview-empty">No content to display.</p>}
      </div>
      {snapshot.line_endings_changed && (
        <p className="subtle" role="status">
          Line endings changed between LF and CRLF.
        </p>
      )}
      {snapshot.truncated && (
        <div className="code-preview-notice" role="note">
          {snapshot.paged
            ? "Long lines are shortened. Selection refers only to the displayed content."
            : "Preview truncated. Selection refers only to the displayed content."}
        </div>
      )}
    </section>
  );
}
