import { describe, expect, test } from "bun:test";

import {
  isInteractiveTarget,
  isTextEntryTarget,
  topmostOpenLayer,
  type ShortcutTarget,
} from "./shortcuts";

function el(tagName: string, attrs: Record<string, string> = {}, editable = false): ShortcutTarget {
  return {
    tagName,
    isContentEditable: editable,
    getAttribute: (name) => attrs[name] ?? null,
  };
}

describe("Space guard", () => {
  test("text fields and contenteditable keep Space", () => {
    for (const tag of ["INPUT", "TEXTAREA", "SELECT"]) {
      expect(isInteractiveTarget(el(tag))).toBe(true);
      expect(isTextEntryTarget(el(tag))).toBe(true);
    }
    expect(isInteractiveTarget(el("DIV", {}, true))).toBe(true);
    expect(isTextEntryTarget(el("DIV", {}, true))).toBe(true);
  });

  test("buttons and links keep Space", () => {
    expect(isInteractiveTarget(el("BUTTON"))).toBe(true);
    expect(isInteractiveTarget(el("A"))).toBe(true);
    expect(isTextEntryTarget(el("BUTTON"))).toBe(false);
  });

  test("ARIA controls and focusable rows keep Space", () => {
    expect(isInteractiveTarget(el("DIV", { role: "slider" }))).toBe(true);
    expect(isInteractiveTarget(el("LI", { role: "menuitem" }))).toBe(true);
    expect(isInteractiveTarget(el("DIV", { tabindex: "0" }))).toBe(true);
  });

  test("plain page content lets Space play and pause", () => {
    expect(isInteractiveTarget(el("BODY"))).toBe(false);
    expect(isInteractiveTarget(el("DIV"))).toBe(false);
    expect(isInteractiveTarget(el("DIV", { tabindex: "-1" }))).toBe(false);
    expect(isInteractiveTarget(null)).toBe(false);
  });
});

describe("topmostOpenLayer", () => {
  const layer = (name: string, open: boolean) => ({ name, isOpen: () => open });

  test("returns the first open layer in topmost-first order", () => {
    const layers = [layer("create", false), layer("picker", true), layer("queue", true)];
    expect(topmostOpenLayer(layers)?.name).toBe("picker");
  });

  test("queue over fullscreen: Escape targets the queue, not the player", () => {
    // Fullscreen is not a layer here; it only closes when this returns null.
    expect(topmostOpenLayer([layer("shortcuts", false), layer("queue", true)])?.name).toBe("queue");
    expect(topmostOpenLayer([layer("shortcuts", false), layer("queue", false)])).toBeNull();
  });
});
