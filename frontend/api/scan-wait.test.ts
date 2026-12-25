import { describe, expect, test } from "bun:test";

import { runScanAndWait, ScanTimeoutError, type ScanEventSource } from "./scan-wait";

type Handlers = {
  progress?: () => void;
  complete?: () => void;
  error?: (message: string) => void;
  unlistened: number;
};

function fakeSource(): { source: ScanEventSource; handlers: Handlers } {
  const handlers: Handlers = { unlistened: 0 };
  const unlisten = () => {
    handlers.unlistened += 1;
  };
  return {
    handlers,
    source: {
      onProgress: async (h) => ((handlers.progress = h), unlisten),
      onComplete: async (h) => ((handlers.complete = h), unlisten),
      onError: async (h) => ((handlers.error = (message) => h(message)), unlisten),
    },
  };
}

describe("runScanAndWait", () => {
  test("subscribes before starting and resolves on complete", async () => {
    const { source, handlers } = fakeSource();
    let subscribedAtStart = false;
    await runScanAndWait(async () => {
      subscribedAtStart = Boolean(handlers.complete && handlers.error);
      handlers.complete?.();
    }, source);
    expect(subscribedAtStart).toBe(true);
    expect(handlers.unlistened).toBe(3);
  });

  test("rejects with the backend message on scan-error", async () => {
    const { source, handlers } = fakeSource();
    const run = runScanAndWait(async () => {
      setTimeout(() => handlers.error?.("Music folder not found: /mnt/music"), 5);
    }, source);
    await expect(run).rejects.toThrow("Music folder not found: /mnt/music");
    expect(handlers.unlistened).toBe(3);
  });

  test("rejects when the start call fails", async () => {
    const { source, handlers } = fakeSource();
    const run = runScanAndWait(async () => {
      throw new Error("ipc down");
    }, source);
    await expect(run).rejects.toThrow("ipc down");
    expect(handlers.unlistened).toBe(3);
  });

  test("times out when the backend goes silent", async () => {
    const { source } = fakeSource();
    const run = runScanAndWait(async () => {}, source, 20);
    await expect(run).rejects.toBeInstanceOf(ScanTimeoutError);
  });

  test("progress events keep the scan alive past the idle timeout", async () => {
    const { source, handlers } = fakeSource();
    const run = runScanAndWait(
      async () => {
        const tick = setInterval(() => handlers.progress?.(), 10);
        setTimeout(() => {
          clearInterval(tick);
          handlers.complete?.();
        }, 150);
      },
      source,
      60,
    );
    await expect(run).resolves.toBeUndefined();
  });

  test("cleans up listeners that registered before Promise.all rejects", async () => {
    const handlers: Handlers = { unlistened: 0 };
    const unlisten = () => {
      handlers.unlistened += 1;
    };
    const source: ScanEventSource = {
      onProgress: async (h) => ((handlers.progress = h), unlisten),
      onComplete: async () => {
        throw new Error("listen failed");
      },
      onError: async (h) => ((handlers.error = (message) => h(message)), unlisten),
    };
    await expect(runScanAndWait(async () => {}, source)).rejects.toThrow("listen failed");
    expect(handlers.unlistened).toBeGreaterThanOrEqual(1);
  });
});
