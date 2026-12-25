/** Raw cover bytes as delivered by Tauri for a `tauri::ipc::Response`.
 *  The IPC fast path hands over an `ArrayBuffer`; the postMessage fallback
 *  can deliver a plain byte array instead. */
export type RawCoverBytes = ArrayBuffer | Uint8Array | number[];

export function toCoverBytes(raw: RawCoverBytes): Uint8Array<ArrayBuffer> {
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  return Uint8Array.from(raw);
}

/** Detect an image MIME type from magic bytes, matching the backend's cover
 *  cache. Unknown formats fall back to JPEG, which is what most tags hold. */
export function sniffImageMime(bytes: Uint8Array): string {
  const starts = (...sig: number[]) => sig.every((b, i) => bytes[i] === b);
  const ascii = (offset: number, text: string) =>
    Array.from(text).every((ch, i) => bytes[offset + i] === ch.charCodeAt(0));
  if (starts(0xff, 0xd8, 0xff)) return "image/jpeg";
  if (starts(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)) return "image/png";
  if (ascii(0, "GIF87a") || ascii(0, "GIF89a")) return "image/gif";
  if (bytes.length >= 12 && ascii(0, "RIFF") && ascii(8, "WEBP")) return "image/webp";
  if (ascii(0, "BM")) return "image/bmp";
  if (starts(0x49, 0x49, 0x2a, 0x00) || starts(0x4d, 0x4d, 0x00, 0x2a)) return "image/tiff";
  return "image/jpeg";
}

/** Split a `get_album_art_batch` body into one entry per requested id, in
 *  request order: each item is a little-endian u32 length then that many
 *  bytes, and length 0 means no cover. A truncated body yields `null` for
 *  the ids it does not cover. */
export function decodeCoverBatch(
  raw: RawCoverBytes,
  count: number,
): Array<Uint8Array<ArrayBuffer> | null> {
  const bytes = toCoverBytes(raw);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out: Array<Uint8Array<ArrayBuffer> | null> = [];
  let offset = 0;
  for (let i = 0; i < count; i += 1) {
    if (offset + 4 > bytes.byteLength) {
      out.push(null);
      continue;
    }
    const len = view.getUint32(offset, true);
    offset += 4;
    if (len === 0 || offset + len > bytes.byteLength) {
      out.push(null);
      offset = len === 0 ? offset : bytes.byteLength;
      continue;
    }
    out.push(bytes.subarray(offset, offset + len));
    offset += len;
  }
  return out;
}
