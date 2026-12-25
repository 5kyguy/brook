import { describe, expect, test } from "bun:test";

import { describeListState, hasActiveFilter } from "./states";

describe("describeListState", () => {
  test("errors are alerts with Retry when a retry is available", () => {
    const view = describeListState({ kind: "error", error: "db locked", fallback: "x" }, true);
    expect(view.role).toBe("alert");
    expect(view.text).toBe("db locked");
    expect(view.retry).toBe(true);
    expect(view.className).toContain("list-state--error");
  });

  test("errors without a retry handler show no Retry", () => {
    expect(describeListState({ kind: "error", error: null, fallback: "Could not load." }, false))
      .toMatchObject({ text: "Could not load.", retry: false });
  });

  test("empty and no-match are calm statuses without Retry", () => {
    const empty = describeListState({ kind: "empty", message: "No tracks yet." }, true);
    const noMatch = describeListState({ kind: "no-match", message: "Nothing matches." }, true);
    expect(empty).toMatchObject({ role: "status", retry: false, text: "No tracks yet." });
    expect(noMatch).toMatchObject({ role: "status", retry: false, text: "Nothing matches." });
    expect(empty.className).not.toBe(noMatch.className);
  });
});

describe("hasActiveFilter", () => {
  test("sorting and paging alone are not a filter", () => {
    expect(hasActiveFilter(undefined)).toBe(false);
    expect(hasActiveFilter({ sortBy: "title", sortOrder: "asc", limit: 200, offset: 0 })).toBe(false);
    expect(hasActiveFilter({ query: "   " })).toBe(false);
  });

  test("query, artist, album, or year narrow the list", () => {
    expect(hasActiveFilter({ query: "love" })).toBe(true);
    expect(hasActiveFilter({ artist: "Nujabes" })).toBe(true);
    expect(hasActiveFilter({ album: "Modal Soul" })).toBe(true);
    expect(hasActiveFilter({ year: 2005 })).toBe(true);
  });
});
