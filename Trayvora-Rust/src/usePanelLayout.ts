import { ChevronDown, ChevronsUpDown } from "lucide-react";
import { createElement, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type KeyboardEvent as ReactKeyboardEvent } from "react";
export function usePanelLayout(onRestore: () => void) {
  const [focused, setFocused] = useState(false);
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || document.querySelector("dialog[open], .modal-backdrop")) return;
      if (event.altKey && event.shiftKey && event.key === "Enter") { event.preventDefault(); setFocused(value => !value); }
      if (event.key === "Escape") setFocused(false);
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);
  return { focused, toggleFocus: () => setFocused(value => !value), restore: () => {
    setFocused(false);
    document.querySelectorAll<HTMLElement>(".composer").forEach(element => { element.style.height = ""; });
    window.dispatchEvent(new Event("trayvora:restore-layout"));
    onRestore();
  } };
}

// Shared UI-only sizing; process and session state stay in Rust.
export function PanelSizing({ target, label }: { target: string; label: string }) {
  const anchor = useRef<HTMLDivElement>(null);
  const [collapsed, setCollapsed] = useState(false);
  const panel = () => anchor.current?.closest<HTMLElement>(target);
  const resize = (height: number) => {
    const element = panel();
    if (!element) return;
    element.style.height = `${Math.max(140, Math.min(window.innerHeight * .65, height))}px`;
    element.style.flex = "0 0 auto";
    element.removeAttribute("data-panel-collapsed");
    setCollapsed(false);
  };
  useEffect(() => {
    const reset = () => { setCollapsed(false); const element = panel(); if (element) { element.removeAttribute("data-panel-collapsed"); element.style.height = ""; element.style.flex = ""; } };
    window.addEventListener("trayvora:restore-layout", reset);
    return () => window.removeEventListener("trayvora:restore-layout", reset);
  }, []);
  return createElement("div", { className: "panel-sizing", ref: anchor },
    createElement("button", { type: "button", "aria-expanded": !collapsed, onClick: () => {
      const element = panel(); if (!element) return;
      element.toggleAttribute("data-panel-collapsed", !collapsed); setCollapsed(!collapsed);
    }, title: (collapsed ? "Expand " : "Collapse ") + label, "aria-label": (collapsed ? "Expand " : "Collapse ") + label }, collapsed ? `Expand ${label}` : createElement(ChevronDown, {size:16})),
    createElement("div", {
      className: "panel-height-grip", role: "separator", tabIndex: 0,
      "aria-label": `Resize ${label} height`, "aria-orientation": "horizontal",
      title: "Drag to resize; Up/Down to resize; Home to reset",
      onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => {
        const element = panel(); if (!element) return;
        event.preventDefault(); event.currentTarget.setPointerCapture(event.pointerId);
        event.currentTarget.dataset.startY = String(event.clientY);
        event.currentTarget.dataset.startHeight = String(element.getBoundingClientRect().height);
      },
      onPointerMove: (event: ReactPointerEvent<HTMLDivElement>) => {
        if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
        resize(Number(event.currentTarget.dataset.startHeight) + Number(event.currentTarget.dataset.startY) - event.clientY);
      },
      onPointerUp: (event: ReactPointerEvent<HTMLDivElement>) => { if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId); },
      onKeyDown: (event: ReactKeyboardEvent<HTMLDivElement>) => {
        if (event.key === "Home") { event.preventDefault(); const element = panel(); if (element) { element.style.height = ""; element.style.flex = ""; } }
        if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
        event.preventDefault(); resize((panel()?.getBoundingClientRect().height ?? 200) + (event.key === "ArrowUp" ? 1 : -1) * (event.shiftKey ? 64 : 16));
      },
    }, createElement(ChevronsUpDown, {size:15})));
}
