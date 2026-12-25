import { describe, expect, test } from "bun:test";

import { decodeCoverBatch, sniffImageMime, toCoverBytes } from "./cover-bytes";

const ascii = (text: string) => Array.from(text, (ch) => ch.charCodeAt(0));

describe("toCoverBytes", () => {
  test("accepts ArrayBuffer, Uint8Array and number arrays", () => {
    expect(Array.from(toCoverBytes(new Uint8Array([1, 2]).buffer))).toEqual([1, 2]);
    expect(Array.from(toCoverBytes(new Uint8Array([3])))).toEqual([3]);
    expect(Array.from(toCoverBytes([4, 5]))).toEqual([4, 5]);
  });
});

describe("sniffImageMime", () => {
  test("detects formats from magic bytes", () => {
    expect(sniffImageMime(new Uint8Array([0xff, 0xd8, 0xff, 0xe0]))).toBe("image/jpeg");
    expect(sniffImageMime(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))).toBe(
      "image/png",
    );
    expect(sniffImageMime(new Uint8Array(ascii("GIF89a..")))).toBe("image/gif");
    expect(sniffImageMime(new Uint8Array(ascii("RIFF\0\0\0\0WEBPVP8 ")))).toBe("image/webp");
    expect(sniffImageMime(new Uint8Array(ascii("BM......")))).toBe("image/bmp");
    expect(sniffImageMime(new Uint8Array([0x49, 0x49, 0x2a, 0x00]))).toBe("image/tiff");
  });

  test("falls back to jpeg for unknown or empty data", () => {
    expect(sniffImageMime(new Uint8Array())).toBe("image/jpeg");
    expect(sniffImageMime(new Uint8Array(ascii("RIFF\0\0\0\0WAVE")))).toBe("image/jpeg");
  });
});

describe("decodeCoverBatch", () => {
  test("splits length-prefixed items in request order", () => {
    const body = new Uint8Array([2, 0, 0, 0, 0xff, 0xd8, 0, 0, 0, 0, 1, 0, 0, 0, 7]);
    const items = decodeCoverBatch(body.buffer, 3);
    expect(items.map((item) => (item ? Array.from(item) : null))).toEqual([
      [0xff, 0xd8],
      null,
      [7],
    ]);
  });

  test("returns null for ids a truncated body does not cover", () => {
    const body = [5, 0, 0, 0, 1, 2];
    expect(decodeCoverBatch(body, 2)).toEqual([null, null]);
    expect(decodeCoverBatch([], 1)).toEqual([null]);
  });
});
