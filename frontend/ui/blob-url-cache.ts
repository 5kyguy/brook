/**
 * A bounded least-recently-used map from a key to an object URL. Evicting or
 * replacing a `blob:` URL revokes it, so long sessions do not keep every
 * cover they ever showed alive in memory. Non-blob values (the bundled
 * placeholder path) are cached the same way but never revoked.
 */
export class BlobUrlLru {
  private readonly entries = new Map<string, string>();

  constructor(
    private readonly capacity: number,
    private readonly revoke: (url: string) => void = (url) => URL.revokeObjectURL(url),
  ) {
    if (!Number.isInteger(capacity) || capacity < 1) {
      throw new RangeError(`BlobUrlLru capacity must be a positive integer, got ${capacity}`);
    }
  }

  get size(): number {
    return this.entries.size;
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

  /** Store a URL as most recently used, revoking what it replaces or evicts. */
  set(key: string, url: string): void {
    const previous = this.entries.get(key);
    if (previous !== undefined) {
      this.entries.delete(key);
      if (previous !== url) this.release(previous);
    }
    this.entries.set(key, url);
    while (this.entries.size > this.capacity) {
      const oldest = this.entries.keys().next();
      if (oldest.done) break;
      const evicted = this.entries.get(oldest.value);
      this.entries.delete(oldest.value);
      if (evicted !== undefined) this.release(evicted);
    }
  }

  /** Drop every entry and revoke every blob URL. */
  clear(): void {
    for (const url of this.entries.values()) this.release(url);
    this.entries.clear();
  }

  private release(url: string): void {
    if (url.startsWith("blob:")) this.revoke(url);
  }
}
