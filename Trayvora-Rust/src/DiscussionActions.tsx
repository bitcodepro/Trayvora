import { type ReactNode, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { AgentIcon } from "./AgentIcon";
import ReadableReply from "./ReadableReply";
import { invoke } from "@tauri-apps/api/core";
import { Check, Copy, Ellipsis, Forward, GitCompareArrows, GitPullRequest, Route } from "lucide-react";

export function RoutePreview({ agent, next, rounds, text }: {
  agent: string; next: string; rounds: number; text: string;
}) {
  const query = next === "reply" ? text : "";
  const [route, setRoute] = useState<{ steps: string[]; inferred: boolean }>();
  useEffect(() => {
    let current = true;
    const timer = setTimeout(() => {
      void invoke<NonNullable<typeof route>>("preview_route", {
        agent, delivery: { next, rounds }, text: query,
      }).then(result => { if (current) setRoute(result); }, () => { if (current) setRoute(undefined); });
    }, next === "reply" ? 180 : 0);
    return () => { current = false; clearTimeout(timer); };
  }, [agent, next, rounds, query]);
  if (!route || route.steps.length < 2) return null;
  const names = route.steps.map(id => id === "claude" ? "Claude" : "Codex");
  const order = names.join(" → ");
  const label = names.length + " planned turns";
  const hint = (route.inferred ? "Routing phrase · " : "") + order + " · " + label;
  const shown = route.steps.length > 5 ? [...route.steps.slice(0, 2), "more", route.steps.at(-1)!] : route.steps;
  return <span className={"route-preview" + (route.inferred ? " inferred" : "")} role="status" aria-label={hint} title={hint}>
    <Route size={14}/>
    <span className="route-icons">{shown.map((step, index) =>
      <span key={index}>{index > 0 && "→"}{step === "more" ? "…" : <AgentIcon agent={step} size={14}/>}</span>
    )}</span>
    <span>{route.inferred ? "Auto · " : ""}{names.length} turns</span>
  </span>;
}

type ActionProps = {
  children?: ReactNode;
  messageId: string; content: string; peer?: string;
  onPrepare: (forward: boolean, excerpt?: string) => void;
  onError: (reason: string) => void;
};

function selectionIn(id: string) {
  const selection = window.getSelection();
  const host = document.getElementById("message-" + id)?.querySelector(".message-text");
  if (!selection || !host || selection.isCollapsed || !host.contains(selection.anchorNode) || !host.contains(selection.focusNode)) return;
  return selection.toString().trim() || undefined;
}


function MessageOptions({ children }: { children: ReactNode }) {
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const id = useId();
  const [open, setOpen] = useState(false);
  useLayoutEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    const outside = (event: Event) => {
      if (!panel.current?.contains(event.target as Node) && !button.current?.contains(event.target as Node)) close();
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      close();
      button.current?.focus();
    };
    const target = button.current?.getBoundingClientRect();
    const menu = panel.current;
    if (target && menu) {
      if (menu.showPopover && !menu.matches(":popover-open")) menu.showPopover();
      const top = target.bottom + 4 + menu.offsetHeight <= window.innerHeight - 8
        ? target.bottom + 4 : Math.max(8, target.top - 4 - menu.offsetHeight);
      menu.style.top = top + "px";
      menu.style.left = Math.max(8, target.right - menu.offsetWidth) + "px";
      menu.querySelector("button")?.focus({ preventScroll: true });
    }
    window.addEventListener("resize", close);
    window.addEventListener("scroll", outside, true);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside, true);
    document.addEventListener("keydown", escape, true);
    return () => {
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", outside, true);
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside, true);
      document.removeEventListener("keydown", escape, true);
    };
  }, [open]);
  return <>
    <button type="button" ref={button} title="More actions" aria-label="More actions"
      aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => setOpen(!open)}>
      <Ellipsis size={16} />
    </button>
    {open && <div ref={panel} popover="manual" id={id} className="reply-menu" role="group" aria-label="Message actions"
      onClick={() => setOpen(false)}>{children}</div>}
  </>;
}

export function ReplyActions({ messageId, content, peer, onPrepare, onError, children }: ActionProps) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const id = setTimeout(() => setCopied(false), 1600);
    return () => clearTimeout(id);
  }, [copied]);
  async function copy(markdown: boolean) {
    const host = document.getElementById("message-" + messageId)?.querySelector<HTMLElement>(".message-text");
    const text = markdown ? content : selectionIn(messageId) || host?.innerText.trim() || content;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch (error) { onError(String(error)); }
  }
  return <div className="reply-actions" onMouseDown={event => { if (event.button === 0) event.preventDefault(); }}>
    {content.trim() && <button type="button" title="Copy selected text or the visible reply"
      aria-label={copied ? "Copied" : "Copy"} onClick={() => void copy(false)}>
      {copied ? <Check className="reply-copied" size={14}/> : <Copy size={14}/>}
    </button>}
    {peer && <>
      <button type="button" aria-label={"Forward to " + peer} title={"Forward the selection or reply to " + peer + " as a draft"} onClick={() => onPrepare(true, selectionIn(messageId))}>
        <Forward size={14}/> <span className="reply-forward">Forward</span>
      </button>
      <button type="button" aria-label={"Review with " + peer} title={"Prepare a review request for " + peer} onClick={() => onPrepare(false, selectionIn(messageId))}>
        <GitPullRequest size={14}/>
      </button>
    </>}
    <MessageOptions>
      {content.trim() && <button type="button" title="Copy original Markdown with links" onClick={() => void copy(true)}>
        <Copy size={14} /> Copy Markdown
      </button>}
      {children}
    </MessageOptions>
  </div>;
}

type ComparisonReply = { agent: string; content: string };

export function CompareReplies({ first, second, label = "Compare replies" }: { first: ComparisonReply; second: ComparisonReply; label?: string }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [open, setOpen] = useState(false);
  return <>
    <button className="compare-trigger" onClick={() => { setOpen(true); dialog.current?.showModal(); }}>
      <GitCompareArrows size={15}/> {label}
    </button>
    <dialog className="reply-comparison" ref={dialog} aria-label={label} onClose={() => setOpen(false)}>
      <header className="bar"><strong>{label}</strong><div className="spacer"/>
        <button onClick={() => dialog.current?.close()}>Close</button>
      </header>
      {open && <div className="comparison-panes">
        {[first, second].map(reply => <section key={reply.agent}>
          <h3><AgentIcon agent={reply.agent}/> {reply.agent === "claude" ? "Claude" : "Codex"}</h3>
          <div className="message-text" tabIndex={0}><ReadableReply content={reply.content}/></div>
        </section>)}
      </div>}
    </dialog>
  </>;
}
