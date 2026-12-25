/**
 * A bounded least-recently-used map from a key to an object URL. Evicting or
 * replacing a `blob:` URL revokes it, so long sessions do not keep every
 * cover they ever showed alive in memory. Non-blob values (the bundled
 * placeholder path) are cached the same way but never revoked.
 *
 * A URL that `isInUse` reports as still shown (an `<img>` bound to it) is
 * not revoked on eviction. It moves to a pending set and is revoked by a
 * later sweep once nothing shows it. Every `set` sweeps, so pending only
 * holds URLs that were still on screen at the last sweep.
 */
export class BlobUrlLru {
  private readonly entries = new Map<string, string>();
  private readonly pending = new Set<string>();

  constructor(
    private readonly capacity: number,
    private readonly revoke: (url: string) => void = (url) => URL.revokeObjectURL(url),
    private readonly isInUse: (url: string) => boolean = () => false,
  ) {
    if (!Number.isInteger(capacity) || capacity < 1) {
      throw new RangeError(`BlobUrlLru capacity must be a positive integer, got ${capacity}`);
    }
  }

  get size(): number {
    return this.entries.size;
  }

  /** Evicted URLs kept alive because something still shows them. */
  get pendingSize(): number {
    return this.pending.size;
  }

  has(key: string): boolean {
    return this.entries.has(key);
  }

  /** Look up a URL and mark it most recently used. */
  get(key: string): string | undefined {
    const url = this.entries.get(key);
    if (url === undefined) return undefined;
    this.entries.delete(key);
    this.entries.set(key, url);
    return url;
  }

  /** Store a URL as most recently used, releasing what it replaces or evicts. */
  set(key: string, url: string): void {
    this.sweep();
    const previous = this.entries.get(key);
    if (previous !== undefined) {
      this.entries.delete(key);
      if (previous !== url) this.release(previous);
    }
    this.pending.delete(url);
    this.entries.set(key, url);
    while (this.entries.size > this.capacity) {
      const oldest = this.entries.keys().next();
      if (oldest.done) break;
      const evicted = this.entries.get(oldest.value);
      this.entries.delete(oldest.value);
      if (evicted !== undefined) this.release(evicted);
    }
  }

  /** Revoke pending URLs that nothing shows any more. */
  sweep(): void {
    for (const url of this.pending) {
      if (this.isInUse(url)) continue;
      this.pending.delete(url);
      this.revoke(url);
    }
  }

  /** Drop every entry and revoke every blob URL, shown or not. */
  clear(): void {
    for (const url of this.entries.values()) {
      if (url.startsWith("blob:")) this.revoke(url);
    }
    for (const url of this.pending) this.revoke(url);
    this.entries.clear();
    this.pending.clear();
  }

  private release(url: string): void {
    if (!url.startsWith("blob:")) return;
    if (this.isInUse(url)) this.pending.add(url);
    else this.revoke(url);
  }
}
