import { invoke } from "@tauri-apps/api/core";

export type MediaTarget =
  | { kind: "workspace"; rootId: string; relative: string }
  | { kind: "attachment"; attachmentId: string }
  | { kind: "link"; reference: string; messageId?: string };
export interface PreviewImage {
  src: string;
  width: number;
  height: number;
  title: string;
}
const MAX_METADATA = 64 * 1024;
const MAX_IMAGE = 24 * 1024 * 1024;
const MIME_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
]);

/** Returns a local Blob URL. The caller must revoke it when no longer used. */
export async function readImage(
  id: string,
  target: MediaTarget,
  thumbnail: boolean,
): Promise<PreviewImage> {
  const packet = await invoke<ArrayBuffer>("read_preview_image", {
    id,
    target,
    thumbnail,
  });
  if (
    !(packet instanceof ArrayBuffer) ||
    packet.byteLength < 5 ||
    packet.byteLength > MAX_METADATA + MAX_IMAGE + 4
  )
    throw new Error("Invalid image preview response.");
  const metadataSize = new DataView(packet).getUint32(0, true);
  if (
    metadataSize === 0 ||
    metadataSize > MAX_METADATA ||
    metadataSize >= packet.byteLength - 4
  )
    throw new Error("Invalid image preview metadata.");
  let metadata: unknown;
  try {
    metadata = JSON.parse(
      new TextDecoder("utf-8", { fatal: true }).decode(
        new Uint8Array(packet, 4, metadataSize),
      ),
    );
  } catch {
    throw new Error("Unreadable image preview metadata.");
  }
  if (!metadata || typeof metadata !== "object")
    throw new Error("Invalid image preview metadata.");
  const value = metadata as Record<string, unknown>;
  const { mime, width, height, title } = value;
  if (
    typeof mime !== "string" ||
    !MIME_TYPES.has(mime) ||
    typeof width !== "number" ||
    typeof height !== "number" ||
    !Number.isSafeInteger(width) ||
    !Number.isSafeInteger(height) ||
    width < 1 ||
    height < 1 ||
    width > 32768 ||
    height > 32768 ||
    width * height > 16_000_000 ||
    typeof title !== "string" ||
    title.length > 8192
  )
    throw new Error("Unsupported image preview.");
  const bytes = packet.slice(4 + metadataSize);
  if (bytes.byteLength === 0 || bytes.byteLength > MAX_IMAGE)
    throw new Error("Image preview is too large.");
  return {
    src: URL.createObjectURL(new Blob([bytes], { type: mime })),
    width,
    height,
    title,
  };
}
