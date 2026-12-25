import { describe, expect, test } from "bun:test";

import { sliderKeyValue } from "./slider";

const seek = { step: 5, bigStep: 30 };

describe("sliderKeyValue", () => {
  test("arrows step down and up", () => {
    expect(sliderKeyValue("ArrowLeft", 60, 200, seek)).toBe(55);
    expect(sliderKeyValue("ArrowDown", 60, 200, seek)).toBe(55);
    expect(sliderKeyValue("ArrowRight", 60, 200, seek)).toBe(65);
    expect(sliderKeyValue("ArrowUp", 60, 200, seek)).toBe(65);
  });

  test("page keys take big steps; bigStep defaults to ten steps", () => {
    expect(sliderKeyValue("PageUp", 60, 200, seek)).toBe(90);
    expect(sliderKeyValue("PageDown", 60, 200, seek)).toBe(30);
    expect(sliderKeyValue("PageUp", 0.5, 1, { step: 0.01 })).toBeCloseTo(0.6);
  });

  test("Home and End jump to the ends", () => {
    expect(sliderKeyValue("Home", 60, 200, seek)).toBe(0);
    expect(sliderKeyValue("End", 60, 200, seek)).toBe(200);
  });

  test("clamps to the range", () => {
    expect(sliderKeyValue("ArrowLeft", 2, 200, seek)).toBe(0);
    expect(sliderKeyValue("ArrowRight", 0.98, 1, { step: 0.05 })).toBe(1);
  });

  test("ignores other keys", () => {
    expect(sliderKeyValue(" ", 60, 200, seek)).toBeNull();
    expect(sliderKeyValue("a", 60, 200, seek)).toBeNull();
  });
});
