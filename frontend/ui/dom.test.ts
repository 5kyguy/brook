import { describe, expect, test } from "bun:test";

import { errorMessage, escapeHtml, isActivationKey } from "./dom";

describe("escapeHtml", () => {
  test("neutralises markup in names", () => {
    expect(escapeHtml('<img src=x onerror="alert(1)">')).toBe(
      "&lt;img src=x onerror=&quot;alert(1)&quot;&gt;",
    );
  });

  test("escapes quotes so values are safe inside attributes", () => {
    expect(escapeHtml(`a"b'c`)).toBe("a&quot;b&#39;c");
  });

  test("escapes ampersands first, so entities are not double-decoded", () => {
    expect(escapeHtml("Simon & Garfunkel &lt;live&gt;")).toBe(
      "Simon &amp; Garfunkel &amp;lt;live&amp;gt;",
    );
  });

  test("leaves plain text alone", () => {
    expect(escapeHtml("Café del Mar – Vol. 1")).toBe("Café del Mar – Vol. 1");
  });
});

describe("errorMessage", () => {
  test("uses an Error's message", () => {
    expect(errorMessage(new Error("disk full"), "fallback")).toBe("disk full");
  });

  test("uses a plain string, which is how Tauri rejects invoke", () => {
    expect(errorMessage("Playlist not found", "fallback")).toBe("Playlist not found");
  });

  test("falls back for empty or unknown errors", () => {
    expect(errorMessage(new Error("  "), "fallback")).toBe("fallback");
    expect(errorMessage("", "fallback")).toBe("fallback");
    expect(errorMessage({ code: 1 }, "fallback")).toBe("fallback");
    expect(errorMessage(undefined, "fallback")).toBe("fallback");
  });
});

describe("isActivationKey", () => {
  test("Enter and Space activate", () => {
    expect(isActivationKey({ key: "Enter" })).toBe(true);
    expect(isActivationKey({ key: " " })).toBe(true);
    expect(isActivationKey({ key: "Spacebar" })).toBe(true);
  });

  test("other keys do not", () => {
    expect(isActivationKey({ key: "a" })).toBe(false);
    expect(isActivationKey({ key: "Escape" })).toBe(false);
    expect(isActivationKey({ key: "Tab" })).toBe(false);
  });
});
