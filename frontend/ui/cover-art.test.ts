import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test";

type Art = { data: Uint8Array<ArrayBuffer>; mimeType: string } | null;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

const art = (): Art => ({ data: new Uint8Array([1, 2, 3]), mimeType: "image/png" });

let thumbCalls: string[] = [];
let batchCalls: string[][] = [];
let thumbReply = deferred<Art>();
let batchReply = deferred<Array<{ id: string; art: Art }>>();

mock.module("../api", () => ({
  isTauri: () => true,
  library: {
    getAlbumArt: async () => art(),
    getAlbumArtThumb: (id: string) => {
      thumbCalls.push(id);
      return thumbReply.promise;
    },
    getAlbumArtBatch: (ids: string[]) => {
      batchCalls.push(ids);
      return batchReply.promise;
    },
  },
}));

const { applyTrackCovers, getTrackCoverUrl } = await import("./cover-art");

const created: string[] = [];
const revoked: string[] = [];
const realCreate = URL.createObjectURL;
const realRevoke = URL.revokeObjectURL;
let mintCount = 0;
URL.createObjectURL = () => {
  const url = `blob:test/${(mintCount += 1)}`;
  created.push(url);
  return url;
};
URL.revokeObjectURL = (url: string) => {
  revoked.push(url);
};
afterAll(() => {
  URL.createObjectURL = realCreate;
  URL.revokeObjectURL = realRevoke;
});

function row(trackId: string) {
  return { dataset: { trackId }, src: "" };
}

function list(...rows: ReturnType<typeof row>[]) {
  return { querySelectorAll: () => rows } as unknown as HTMLElement;
}

const flush = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => {
  thumbCalls = [];
  batchCalls = [];
  thumbReply = deferred<Art>();
  batchReply = deferred<Array<{ id: string; art: Art }>>();
  created.length = 0;
  revoked.length = 0;
});

describe("cover loading races", () => {
  test("a batch waits for a single lookup already in flight", async () => {
    const single = getTrackCoverUrl("t1", "thumb");
    const a = row("t1");
    applyTrackCovers(list(a));
    expect(batchCalls).toEqual([]);

    thumbReply.resolve(art());
    const url = await single;
    await flush();
    expect(a.src).toBe(url);
    expect(created).toEqual([url]);
    expect(revoked).toEqual([]);
  });

  test("a single lookup reuses a batch already in flight", async () => {
    const a = row("t2");
    const b = row("t2");
    applyTrackCovers(list(a, b));
    expect(batchCalls).toEqual([["t2"]]);
    const single = getTrackCoverUrl("t2", "thumb");
    expect(thumbCalls).toEqual([]);

    batchReply.resolve([{ id: "t2", art: art() }]);
    const url = await single;
    expect(a.src).toBe(url);
    expect(b.src).toBe(url);
    expect(created).toEqual([url]);
    expect(revoked).toEqual([]);
  });

  test("a lookup after a batch resolved reuses the batch URL", async () => {
    const a = row("t3");
    applyTrackCovers(list(a));
    batchReply.resolve([{ id: "t3", art: art() }]);
    await flush();
    const winner = a.src;
    expect(winner).toStartWith("blob:");

    expect(await getTrackCoverUrl("t3", "thumb")).toBe(winner);
    expect(created).toEqual([winner]);
    expect(revoked).toEqual([]);
  });

  test("a recycled row keeps its new track's cover", async () => {
    const a = row("t4");
    applyTrackCovers(list(a));
    a.dataset.trackId = "t5";
    a.src = "blob:other";
    batchReply.resolve([{ id: "t4", art: art() }]);
    await flush();
    expect(a.src).toBe("blob:other");
  });
});
