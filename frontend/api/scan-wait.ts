/** Waits for one background library scan to finish, fail, or go silent. */

/** No scan event for this long means the backend stopped answering. */
export const SCAN_IDLE_TIMEOUT_MS = 180_000;

export class ScanTimeoutError extends Error {
  constructor() {
    super("The library scan stopped responding. Check the music folder and retry.");
    this.name = "ScanTimeoutError";
  }
}

export type Unlisten = () => void;

export class ScanFailedError extends Error {
  readonly code?: string;

  constructor(message: string, code?: string) {
    super(message);
    this.name = "ScanFailedError";
    this.code = code;
  }
}

export interface ScanEventSource {
  onProgress(handler: () => void): Promise<Unlisten>;
  onComplete(handler: () => void): Promise<Unlisten>;
  onError(handler: (message: string, code?: string) => void): Promise<Unlisten>;
}

/**
 * Subscribe first, then call `start`, so a fast scan cannot finish before
 * the listeners exist. Resolves on `library:scan-complete`, rejects with the
 * backend message on `library:scan-error`, and rejects with
 * {@link ScanTimeoutError} when no scan event arrives for `idleTimeoutMs`.
 */
export async function runScanAndWait(
  start: () => Promise<void>,
  source: ScanEventSource,
  idleTimeoutMs: number = SCAN_IDLE_TIMEOUT_MS,
): Promise<void> {
  let settle: { resolve: () => void; reject: (error: Error) => void } | null = null;
  let done = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const finished = new Promise<void>((resolve, reject) => {
    settle = { resolve, reject };
  });

  const finish = (error?: Error) => {
    if (done) return;
    done = true;
    clearTimeout(timer);
    if (error) settle?.reject(error);
    else settle?.resolve();
  };
  const armIdleTimer = () => {
    if (done) return;
    clearTimeout(timer);
    timer = setTimeout(() => finish(new ScanTimeoutError()), idleTimeoutMs);
  };

  const subscriptions = await Promise.allSettled([
    source.onProgress(armIdleTimer),
    source.onComplete(() => finish()),
    source.onError((message, code) =>
      finish(new ScanFailedError(message || "Library scan failed.", code)),
    ),
  ]);
  const unlisteners: Unlisten[] = [];
  let subscribeError: unknown;
  for (const result of subscriptions) {
    if (result.status === "fulfilled") unlisteners.push(result.value);
    else if (subscribeError === undefined) subscribeError = result.reason;
  }
  if (subscribeError !== undefined) {
    for (const unlisten of unlisteners) unlisten();
    throw subscribeError instanceof Error ? subscribeError : new Error(String(subscribeError));
  }

  try {
    armIdleTimer();
    await start();
  } catch (error) {
    finish(error instanceof Error ? error : new Error(String(error)));
  }

  try {
    await finished;
  } finally {
    clearTimeout(timer);
    for (const unlisten of unlisteners) unlisten();
  }
}
