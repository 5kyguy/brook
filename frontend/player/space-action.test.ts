import { describe, expect, test } from "bun:test";

import { spaceAction, type ShortcutTarget } from "./shortcuts";

const body: ShortcutTarget = { tagName: "BODY", isContentEditable: false, getAttribute: () => null };
const button: ShortcutTarget = { tagName: "BUTTON", isContentEditable: false, getAttribute: () => null };

describe("spaceAction", () => {
  test("toggles playback on a plain press", () => {
    expect(spaceAction({ target: body })).toBe("toggle");
  });

  test("swallows auto-repeat so holding Space does not flicker playback", () => {
    expect(spaceAction({ target: body, repeat: true })).toBe("swallow");
  });

  test("leaves IME composition and focused controls alone", () => {
    expect(spaceAction({ target: body, isComposing: true })).toBe("ignore");
    expect(spaceAction({ target: button })).toBe("ignore");
    expect(spaceAction({ target: button, repeat: true })).toBe("ignore");
  });
});
