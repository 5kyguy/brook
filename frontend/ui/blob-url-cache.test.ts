import { describe, expect, test } from "bun:test";

import { BlobUrlLru } from "./blob-url-cache";

function cache(capacity: number) {
  const revoked: string[] = [];
  const lru = new BlobUrlLru(capacity, (url) => revoked.push(url));
  return { lru, revoked };
}

describe("BlobUrlLru", () => {
  test("evicts the least recently used entry and revokes its URL", () => {
    const { lru, revoked } = cache(2);
    lru.set("a", "blob:a");
    lru.set("b", "blob:b");
    lru.set("c", "blob:c");
    expect(lru.size).toBe(2);
    expect(lru.has("a")).toBe(false);
    expect(revoked).toEqual(["blob:a"]);
  });

  test("get marks an entry as recently used", () => {
    const { lru, revoked } = cache(2);
    lru.set("a", "blob:a");
    lru.set("b", "blob:b");
    expect(lru.get("a")).toBe("blob:a");
    lru.set("c", "blob:c");
    expect(lru.has("a")).toBe(true);
    expect(lru.has("b")).toBe(false);
    expect(revoked).toEqual(["blob:b"]);
  });

  test("replacing a key revokes the old URL but not a repeated one", () => {
    const { lru, revoked } = cache(3);
    lru.set("a", "blob:a1");
    lru.set("a", "blob:a1");
    expect(revoked).toEqual([]);
    lru.set("a", "blob:a2");
    expect(revoked).toEqual(["blob:a1"]);
    expect(lru.get("a")).toBe("blob:a2");
    expect(lru.size).toBe(1);
  });

  test("never revokes non-blob values such as the placeholder", () => {
    const { lru, revoked } = cache(1);
    lru.set("a", "./assets/appicon.png");
    lru.set("b", "./assets/appicon.png");
    lru.set("c", "blob:c");
    expect(revoked).toEqual([]);
  });

  test("clear revokes every blob URL", () => {
    const { lru, revoked } = cache(4);
    lru.set("a", "blob:a");
    lru.set("b", "./assets/appicon.png");
    lru.set("c", "blob:c");
    lru.clear();
    expect(lru.size).toBe(0);
    expect(revoked.sort()).toEqual(["blob:a", "blob:c"]);
  });

  test("stays bounded across many inserts", () => {
    const { lru, revoked } = cache(10);
    for (let i = 0; i < 1000; i += 1) lru.set(`t${i}`, `blob:${i}`);
    expect(lru.size).toBe(10);
    expect(revoked.length).toBe(990);
    expect(lru.has("t999")).toBe(true);
    expect(lru.has("t989")).toBe(false);
  });

  test("rejects a capacity below one", () => {
    expect(() => new BlobUrlLru(0)).toThrow(RangeError);
    expect(() => new BlobUrlLru(1.5)).toThrow(RangeError);
  });

  test("keeps an evicted URL that is still shown until a sweep finds it unused", () => {
    const shown = new Set(["blob:a"]);
    const revoked: string[] = [];
    const lru = new BlobUrlLru(1, (url) => revoked.push(url), (url) => shown.has(url));
    lru.set("a", "blob:a");
    lru.set("b", "blob:b");
    expect(lru.has("a")).toBe(false);
    expect(lru.size).toBe(1);
    expect(lru.pendingSize).toBe(1);
    expect(revoked).toEqual([]);

    lru.sweep();
    expect(revoked).toEqual([]);

    shown.delete("blob:a");
    lru.set("c", "blob:c");
    expect(revoked).toEqual(["blob:a", "blob:b"]);
    expect(lru.pendingSize).toBe(0);
  });

  test("defers a replaced URL that is still shown", () => {
    const shown = new Set(["blob:a1"]);
    const revoked: string[] = [];
    const lru = new BlobUrlLru(4, (url) => revoked.push(url), (url) => shown.has(url));
    lru.set("a", "blob:a1");
    lru.set("a", "blob:a2");
    expect(revoked).toEqual([]);
    expect(lru.get("a")).toBe("blob:a2");
    shown.clear();
    lru.sweep();
    expect(revoked).toEqual(["blob:a1"]);
  });

  test("only shown URLs wait, so pending stays bounded under scroll churn", () => {
    const shown = new Set<string>();
    const revoked: string[] = [];
    const lru = new BlobUrlLru(10, (url) => revoked.push(url), (url) => shown.has(url));
    for (let i = 0; i < 1000; i += 1) {
      const url = `blob:${i}`;
      lru.set(`t${i}`, url);
      // A window of 20 rows on screen, scrolling one row per insert.
      shown.add(url);
      shown.delete(`blob:${i - 20}`);
    }
    expect(lru.size).toBe(10);
    expect(lru.pendingSize).toBeLessThanOrEqual(20);
    expect(revoked.length + lru.pendingSize + lru.size).toBe(1000);
  });

  test("clear revokes pending URLs too", () => {
    const revoked: string[] = [];
    const lru = new BlobUrlLru(1, (url) => revoked.push(url), () => true);
    lru.set("a", "blob:a");
    lru.set("b", "blob:b");
    lru.clear();
    expect(revoked.sort()).toEqual(["blob:a", "blob:b"]);
    expect(lru.pendingSize).toBe(0);
  });
});
