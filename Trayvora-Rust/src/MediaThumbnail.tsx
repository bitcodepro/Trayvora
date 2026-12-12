import { useEffect, useRef, useState } from "react";
import { Image as ImageIcon, RefreshCw } from "lucide-react";
import { readImage, type MediaTarget, type PreviewImage } from "./media";
import "./media-thumbnail.css";

export interface MediaThumbnailProps {
  sessionId: string;
  target: MediaTarget;
  label: string;
  onOpen: () => void;
}
export default function MediaThumbnail({
  sessionId,
  target,
  label,
  onOpen,
}: MediaThumbnailProps) {
  const host = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [image, setImage] = useState<PreviewImage | null>(null);
  const [error, setError] = useState(false);
  const [retry, setRetry] = useState(0);
  const targetKey = JSON.stringify(target);
  useEffect(() => {
    const element = host.current;
    if (!element) return;
    if (typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: "160px" },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    setImage(null);
    setError(false);
    if (!visible) return;
    let live = true;
    let objectUrl: string | undefined;
    void readImage(sessionId, JSON.parse(targetKey) as MediaTarget, true)
      .then((result) => {
        if (!live) {
          URL.revokeObjectURL(result.src);
          return;
        }
        objectUrl = result.src;
        setImage(result);
      })
      .catch(() => {
        if (live) setError(true);
      });
    return () => {
      live = false;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [sessionId, targetKey, visible, retry]);
  return (
    <span ref={host} className="media-thumbnail">
      {error ? (
        <span className="media-thumbnail-fallback">
          <ImageIcon size={24} aria-hidden="true" />
          <span>Preview unavailable</span>
          <button
            type="button"
            onClick={() => setRetry((value) => value + 1)}
            aria-label={"Retry preview of " + label}
          >
            <RefreshCw size={14} />
            Retry
          </button>
        </span>
      ) : (
        <button
          type="button"
          className="media-thumbnail-open"
          onClick={onOpen}
          aria-label={"Open image " + label}
          title={label}
        >
          {image ? (
            <img
              src={image.src}
              width={image.width}
              height={image.height}
              alt={label}
              onError={() => setError(true)}
              draggable={false}
            />
          ) : (
            <span className="media-thumbnail-loading" role="status">
              <ImageIcon size={26} aria-hidden="true" />
              <span>{visible ? "Loading preview…" : "Image preview"}</span>
            </span>
          )}
        </button>
      )}
      <span className="media-thumbnail-caption" title={label}>
        {label}
      </span>
    </span>
  );
}
