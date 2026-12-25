import { afterEach, describe, expect, test } from "bun:test";

import { prefersReducedMotion, REDUCED_MOTION_QUERY } from "./motion";

const globals = globalThis as { window?: unknown };
const original = globals.window;

afterEach(() => {
  globals.window = original;
});

describe("prefersReducedMotion", () => {
  test("reads the reduced-motion media query", () => {
    const asked: string[] = [];
    globals.window = {
      matchMedia: (query: string) => {
        asked.push(query);
        return { matches: true };
      },
    };
    expect(prefersReducedMotion()).toBe(true);
    expect(asked).toEqual([REDUCED_MOTION_QUERY]);
  });

  test("is false when motion is allowed or matchMedia is missing", () => {
    globals.window = { matchMedia: () => ({ matches: false }) };
    expect(prefersReducedMotion()).toBe(false);
    globals.window = {};
    expect(prefersReducedMotion()).toBe(false);
    globals.window = undefined;
    expect(prefersReducedMotion()).toBe(false);
  });
});
