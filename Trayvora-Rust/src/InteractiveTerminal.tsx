import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import {
  Copy,
  Maximize,
  RefreshCw,
  Square,
  TerminalSquare,
  X,
} from "lucide-react";
import "@xterm/xterm/css/xterm.css";
import "./interactive-terminal.css";
import { PanelSizing } from "./usePanelLayout";

export interface InteractiveTerminalRoute {
  id: string;
  scope: string;
  agent: "codex" | "claude" | "powershell";
  title: string;
  status: string;
}
export interface InteractiveTerminalProps {
  terminal: InteractiveTerminalRoute | null;
  visible: boolean;
  onStart?: () => void;
  onStop?: () => void;
  onRestart?: () => void;
  onClose?: () => void;
}
interface TerminalSnapshot {
  startSeq: number;
  nextSeq: number;
  gap: boolean;
  bytes: number[];
  exited: number | null;
  error: string | null;
}
/** Native owns processes, route validation, replay bounds and replacement decisions. */
export default function InteractiveTerminal({
  terminal,
  visible,
  onStart,
  onStop,
  onRestart,
  onClose,
}: InteractiveTerminalProps) {
  const host = useRef<HTMLDivElement>(null);
  const instance = useRef<Terminal | null>(null);
  const fitter = useRef<FitAddon | null>(null);
  const [failure, setFailure] = useState("");
  const [exitCode, setExitCode] = useState<number | null>(null);
  const [hasSelection, setHasSelection] = useState(false);
  const [retry, setRetry] = useState(0);
  const routeKey = terminal
    ? JSON.stringify([terminal.id, terminal.scope])
    : "";
  const route = useRef(terminal);
  route.current = terminal;
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  const after = useRef(0);
  const finished = useRef(false);
  const generation = useRef(0);
  const inputQueue = useRef(Promise.resolve());
  const outputQueue = useRef(Promise.resolve());

  useEffect(() => {
    const element = host.current;
    if (!element || !terminal) return;
    const current = terminal;
    const version = ++generation.current;
    inputQueue.current = Promise.resolve();
    outputQueue.current = Promise.resolve();
    const style = getComputedStyle(element);
    const color = (name: string) => style.getPropertyValue(name).trim();
    const xterm = new Terminal({
      cursorBlink: true,
      convertEol: false,
      allowProposedApi: false,
      fontFamily: color("--font-code") || "Consolas, monospace",
      fontSize: parseFloat(color("--fs-code")) || 13,
      theme: {
        background: color("--bg-input"),
        foreground: color("--text"),
        cursor: color("--accent"),
        selectionBackground: color("--word-selection-bg"),
        black: color("--bg"),
        red: color("--red"),
        green: color("--green"),
        yellow: color("--amber"),
        blue: color("--blue"),
        magenta: color("--pink"),
        cyan: color("--cyan"),
        white: color("--text"),
      },
    });
    const fit = new FitAddon();
    xterm.loadAddon(fit);
    xterm.open(element);
    xterm.attachCustomKeyEventHandler((event) => {
      event.stopPropagation();
      return true;
    });
    // Do not allow process output to open links or mutate the system clipboard.
    const blockClipboard = xterm.parser.registerOscHandler(52, () => true);
    const blockHyperlinks = xterm.parser.registerOscHandler(8, () => true);
    instance.current = xterm;
    fitter.current = fit;
    after.current = 0;
    finished.current = false;
    setFailure("");
    setExitCode(null);
    setHasSelection(false);
    let frame = 0;
    let resizeRunning = false;
    let requestedSize: { cols: number; rows: number } | null = null;
    let lastSize = "";
    async function sendResize() {
      if (resizeRunning || finished.current) return;
      resizeRunning = true;
      try {
        while (
          requestedSize &&
          generation.current === version &&
          !finished.current
        ) {
          const { cols, rows } = requestedSize;
          requestedSize = null;
          const size = cols + "x" + rows;
          if (size === lastSize) continue;
          await invoke("terminal_resize", {
            terminalId: current.id,
            scope: current.scope,
            cols,
            rows,
          });
          lastSize = size;
        }
      } catch (error) {
        if (generation.current === version && !finished.current)
          setFailure(String(error));
      } finally {
        resizeRunning = false;
      }
    }
    const fitAndResize = () => {
      if (
        !visibleRef.current ||
        finished.current ||
        element.clientWidth < 10 ||
        element.clientHeight < 10
      )
        return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (generation.current !== version) return;
        fit.fit();
        requestedSize = {
          cols: Math.min(xterm.cols, 500),
          rows: Math.min(xterm.rows, 500),
        };
        void sendResize();
      });
    };
    const themeObserver = new MutationObserver(() => {
      const currentStyle = getComputedStyle(element);
      const token = (name: string) =>
        currentStyle.getPropertyValue(name).trim();
      xterm.options.theme = {
        background: token("--bg-input"),
        foreground: token("--text"),
        cursor: token("--accent"),
        selectionBackground: token("--word-selection-bg"),
        black: token("--bg"),
        red: token("--red"),
        green: token("--green"),
        yellow: token("--amber"),
        blue: token("--blue"),
        magenta: token("--pink"),
        cyan: token("--cyan"),
        white: token("--text"),
      };
      xterm.options.fontFamily = token("--font-code") || "Consolas, monospace";
      xterm.options.fontSize = parseFloat(token("--fs-code")) || 13;
      fitAndResize();
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["style", "data-theme", "class"],
    });
    const observer = new ResizeObserver(fitAndResize);
    observer.observe(element);
    const input = xterm.onData((data: string) => {
      inputQueue.current = inputQueue.current
        .catch(() => {})
        .then(async () => {
          if (generation.current !== version) return;
          try {
            await invoke("terminal_write", {
              terminalId: current.id,
              scope: current.scope,
              data: Array.from(new TextEncoder().encode(data)),
            });
          } catch (error) {
            if (generation.current === version) setFailure(String(error));
          }
        });
    });
    const selected = xterm.onSelectionChange(() =>
      setHasSelection(xterm.hasSelection()),
    );
    fitAndResize();
    return () => {
      generation.current++;
      cancelAnimationFrame(frame);
      observer.disconnect();
      themeObserver.disconnect();
      input.dispose();
      selected.dispose();
      blockClipboard.dispose();
      blockHyperlinks.dispose();
      if (instance.current === xterm) {
        instance.current = null;
        fitter.current = null;
      }
      xterm.dispose();
    };
  }, [routeKey]);

  useEffect(() => {
    if (!terminal) return;
    const current = terminal;
    const version = generation.current;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      if (!visibleRef.current) {
        timer = setTimeout(() => void poll(), 100);
        return;
      }
      try {
        const snapshot = await invoke<TerminalSnapshot>("terminal_snapshot", {
          terminalId: current.id,
          scope: current.scope,
          after: after.current,
        });
        if (disposed || version !== generation.current) return;
        const xterm = instance.current;
        if (!xterm) return;
        const render = async () => {
          if (disposed || version !== generation.current) return;
          if (snapshot.gap) {
            xterm.reset();
            xterm.writeln("[Earlier terminal output is no longer available.]");
          }
          after.current = snapshot.nextSeq;
          if (snapshot.bytes.length)
            await new Promise<void>((resolve) =>
              xterm.write(new Uint8Array(snapshot.bytes), resolve),
            );
        };
        outputQueue.current = outputQueue.current.catch(() => {}).then(render);
        await outputQueue.current;
        if (disposed || version !== generation.current) return;
        after.current = snapshot.nextSeq;
        setExitCode(snapshot.exited);
        if (snapshot.exited !== null) {
          finished.current = true;
          xterm.options.disableStdin = true;
        }
        if (snapshot.error) setFailure(snapshot.error);
        if (snapshot.exited !== null) return;
      } catch (error) {
        if (disposed || version !== generation.current) return;
        setFailure(String(error));
        return;
      }
      if (!disposed) timer = setTimeout(() => void poll(), 100);
    };
    void poll();
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
    };
  }, [routeKey, retry]);
  useEffect(() => {
    if (visible && host.current?.clientWidth && host.current.clientHeight)
      fitter.current?.fit();
  }, [visible]);
  async function copySelection() {
    const selected = instance.current?.getSelection();
    if (!selected) return;
    try {
      await navigator.clipboard.writeText(selected);
    } catch (error) {
      setFailure("Could not copy selection: " + String(error));
    }
  }
  const ended = exitCode !== null;
  return (
    <section
      className="interactive-terminal"
      aria-label={
        terminal
          ? terminal.agent + " interactive console"
          : "Interactive console"
      }
      hidden={!visible}
    >
      <header className="interactive-terminal-toolbar">
        <TerminalSquare size={16} aria-hidden="true" />
        <strong title={terminal?.title}>
          {terminal?.title ?? "Agent console"}
        </strong>
        <span
          className={
            "interactive-terminal-status" + (ended ? " is-exited" : "")
          }
          role="status"
        >
          {ended
            ? "Exited (" + exitCode + ")"
            : (terminal?.status ?? "Not started")}
        </span>
        <div className="interactive-terminal-controls">
          <PanelSizing target=".discussion-consoles" label="terminal" />
          {terminal && (
            <>
              <button
                type="button"
                title="Copy selected text"
                aria-label="Copy terminal selection"
                disabled={!hasSelection}
                onClick={() => void copySelection()}
              >
                <Copy size={15} />
              </button>
              <button
                type="button"
                title="Focus console"
                aria-label="Focus interactive console"
                onClick={() => instance.current?.focus()}
              >
                <Maximize size={15} />
              </button>
            </>
          )}
          {!terminal && onStart && (
            <button type="button" onClick={onStart}>
              Start console
            </button>
          )}
          {terminal && onStop && (
            <button type="button" onClick={onStop}>
              <Square size={14} />
              {ended ? "Close console" : "Stop"}
            </button>
          )}
          {terminal && onRestart && (
            <button type="button" onClick={onRestart}>
              <RefreshCw size={14} />
              {ended ? "Start again" : "Replace"}
            </button>
          )}
          {onClose && (
            <button
              type="button"
              title="Hide console"
              aria-label="Hide interactive console"
              onClick={onClose}
            >
              <X size={16} />
            </button>
          )}
        </div>
      </header>
      <div
        className="interactive-terminal-screen"
        ref={host}
        aria-label="Terminal input and output"
      />
      {!terminal && (
        <div className="interactive-terminal-empty">
          Start an interactive agent console to use its native commands.
        </div>
      )}
      {failure && (
        <div className="interactive-terminal-error" role="alert">
          <span>{failure}</span>
          {terminal && !ended && (
            <button
              type="button"
              onClick={() => {
                setFailure("");
                setRetry((value) => value + 1);
              }}
            >
              Reconnect output
            </button>
          )}
        </div>
      )}
      <footer className="interactive-terminal-hint">
        Arrow keys and Enter navigate · Esc returns · Ctrl+C interrupts · Select
        text to copy
      </footer>
    </section>
  );
}
