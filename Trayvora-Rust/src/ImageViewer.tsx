import { useCallback, useEffect, useRef, useState } from "react";
import { Maximize, Minus, Plus, RotateCcw, X } from "lucide-react";
import "./image-viewer.css";

export interface ImageViewerProps {
  src: string;
  width: number;
  height: number;
  title: string;
  onClose: () => void;
}
type View = { scale: number; x: number; y: number };
export default function ImageViewer({
  src,
  width,
  height,
  title,
  onClose,
}: ImageViewerProps) {
  const dialog = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const firstButton = useRef<HTMLButtonElement>(null);
  const viewRef = useRef<View>({ scale: 1, x: 0, y: 0 });
  const [view, setView] = useState(viewRef.current);
  const [dragging, setDragging] = useState(false);
  const [failed, setFailed] = useState(false);
  const fitMode = useRef(true);
  const drag = useRef<{
    id: number;
    x: number;
    y: number;
    originX: number;
    originY: number;
  } | null>(null);
  const safeWidth = Math.max(1, width),
    safeHeight = Math.max(1, height);
  const update = useCallback((next: View) => {
    viewRef.current = next;
    setView(next);
  }, []);
  const fit = useCallback(() => {
    const element = viewport.current;
    if (!element) return;
    fitMode.current = true;
    update({
      scale: Math.min(
        1,
        Math.max(
          0.01,
          Math.min(
            (element.clientWidth - 32) / safeWidth,
            (element.clientHeight - 32) / safeHeight,
          ),
        ),
      ),
      x: 0,
      y: 0,
    });
  }, [safeWidth, safeHeight, update]);
  const zoom = useCallback(
    (factor: number, point?: { x: number; y: number }) => {
      const current = viewRef.current;
      const scale = Math.max(0.01, Math.min(16, current.scale * factor));
      const ratio = scale / current.scale;
      fitMode.current = false;
      update({
        scale,
        x: point ? point.x - (point.x - current.x) * ratio : current.x * ratio,
        y: point ? point.y - (point.y - current.y) * ratio : current.y * ratio,
      });
    },
    [update],
  );
  useEffect(() => {
    const previous =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    firstButton.current?.focus();
    return () => {
      if (previous?.isConnected) previous.focus();
    };
  }, []);
  useEffect(() => {
    setFailed(false);
    fitMode.current = true;
    fit();
    const element = viewport.current;
    if (!element) return;
    const observer = new ResizeObserver(() => {
      if (fitMode.current) fit();
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [src, fit]);
  useEffect(() => {
    const element = viewport.current;
    if (!element) return;
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const box = element.getBoundingClientRect();
      zoom(Math.exp(-event.deltaY * 0.0015), {
        x: event.clientX - box.left - box.width / 2,
        y: event.clientY - box.top - box.height / 2,
      });
    };
    element.addEventListener("wheel", wheel, { passive: false });
    return () => element.removeEventListener("wheel", wheel);
  }, [zoom]);
  function keyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    if (event.key === "Tab") {
      const buttons = dialog.current?.querySelectorAll<HTMLButtonElement>(
        "button:not(:disabled)",
      );
      if (!buttons?.length) return;
      const first = buttons[0],
        last = buttons[buttons.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
      return;
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === "+" || event.key === "=") {
      event.preventDefault();
      zoom(1.25);
    } else if (event.key === "-") {
      event.preventDefault();
      zoom(0.8);
    } else if (event.key === "0") {
      event.preventDefault();
      fitMode.current = false;
      update({ scale: 1, x: 0, y: 0 });
    } else if (event.key.toLowerCase() === "f") {
      event.preventDefault();
      fit();
    } else if (
      ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)
    ) {
      event.preventDefault();
      fitMode.current = false;
      const current = viewRef.current;
      update({
        ...current,
        x:
          current.x +
          (event.key === "ArrowLeft"
            ? 40
            : event.key === "ArrowRight"
              ? -40
              : 0),
        y:
          current.y +
          (event.key === "ArrowUp" ? 40 : event.key === "ArrowDown" ? -40 : 0),
      });
    }
  }
  return (
    <div className="image-viewer-backdrop" onKeyDown={keyDown}>
      <div
        ref={dialog}
        className="image-viewer-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={"Image: " + title}
      >
        <header className="image-viewer-header">
          <div className="image-viewer-title" title={title}>
            {title}
          </div>
          <span className="image-viewer-dimensions">
            {width} × {height}
          </span>
          <button
            ref={firstButton}
            type="button"
            aria-label="Close image viewer"
            title="Close (Escape)"
            onClick={onClose}
          >
            <X size={18} />
          </button>
        </header>
        <div
          ref={viewport}
          className={"image-viewer-viewport" + (dragging ? " is-dragging" : "")}
          onPointerDown={(event) => {
            if (event.button !== 0 || failed) return;
            event.preventDefault();
            event.currentTarget.setPointerCapture(event.pointerId);
            const current = viewRef.current;
            drag.current = {
              id: event.pointerId,
              x: event.clientX,
              y: event.clientY,
              originX: current.x,
              originY: current.y,
            };
            setDragging(true);
          }}
          onPointerMove={(event) => {
            const active = drag.current;
            if (!active || active.id !== event.pointerId) return;
            fitMode.current = false;
            update({
              ...viewRef.current,
              x: active.originX + event.clientX - active.x,
              y: active.originY + event.clientY - active.y,
            });
          }}
          onPointerUp={(event) => {
            if (drag.current?.id === event.pointerId) {
              drag.current = null;
              setDragging(false);
              if (event.currentTarget.hasPointerCapture(event.pointerId))
                event.currentTarget.releasePointerCapture(event.pointerId);
            }
          }}
          onPointerCancel={() => {
            drag.current = null;
            setDragging(false);
          }}
          onLostPointerCapture={() => {
            drag.current = null;
            setDragging(false);
          }}
        >
          {failed ? (
            <p role="alert" className="image-viewer-error">
              This image could not be displayed.
            </p>
          ) : (
            <img
              src={src}
              alt={title}
              draggable={false}
              onError={() => setFailed(true)}
              style={{
                width: safeWidth,
                height: safeHeight,
                transform: `translate(-50%, -50%) translate(${view.x}px, ${view.y}px) scale(${view.scale})`,
              }}
            />
          )}
        </div>
        <footer className="image-viewer-footer">
          <span className="image-viewer-help">
            Drag to pan · Scroll to zoom
          </span>
          <div className="image-viewer-controls">
            <button
              type="button"
              aria-label="Zoom out"
              title="Zoom out (−)"
              disabled={failed || view.scale <= 0.01}
              onClick={() => zoom(0.8)}
            >
              <Minus size={17} />
            </button>
            <output aria-label="Zoom level">
              {Math.round(view.scale * 100)}%
            </output>
            <button
              type="button"
              aria-label="Zoom in"
              title="Zoom in (+)"
              disabled={failed || view.scale >= 16}
              onClick={() => zoom(1.25)}
            >
              <Plus size={17} />
            </button>
            <button
              type="button"
              aria-label="Fit image to window"
              title="Fit to window (F)"
              disabled={failed}
              onClick={fit}
            >
              <Maximize size={16} />
              <span>Fit</span>
            </button>
            <button
              type="button"
              aria-label="Reset image to actual size"
              title="Actual size (0)"
              disabled={failed}
              onClick={() => {
                fitMode.current = false;
                update({ scale: 1, x: 0, y: 0 });
              }}
            >
              <RotateCcw size={16} />
              <span>100%</span>
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
