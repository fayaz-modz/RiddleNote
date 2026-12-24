export const SAVE_DEBOUNCE_MS = 1000;
export const SELF_WRITE_WINDOW_MS = 1500;

export interface TabDocRecord {
  relPath: string;
  content: string;
  savedContent: string;
  dirty: boolean;
}

export interface TabSaveAdapters {
  getVaultPath: () => string;
  getTab: (relPath: string) => TabDocRecord | undefined;
  writeFile: (vaultPath: string, relPath: string, content: string) => Promise<void>;
  onSaved?: (vaultPath: string, relPath: string, content: string) => void;
  onError?: (relPath: string, err: unknown) => void;
  onStatus?: (message: string) => void;
  ackCollabDiskSaved?: (vaultPath: string, relPath: string, content: string) => void;
}

/**
 * Owns open-tab persistence concurrency invariants: debouncing, editor flushing,
 * in-flight write queueing, self-write suppression, and collab disk-hash acks.
 */
export class TabSaveState {
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly inFlight = new Set<string>();
  private readonly queued = new Set<string>();
  private readonly lastLocalWrites = new Map<string, number>();
  private readonly pending = new Set<string>();
  private readonly flushers = new Map<string, Set<() => void>>();

  registerFlush(relPath: string, flush: () => void): () => void {
    let set = this.flushers.get(relPath);
    if (!set) {
      set = new Set();
      this.flushers.set(relPath, set);
    }
    set.add(flush);
    return () => {
      const current = this.flushers.get(relPath);
      if (!current) return;
      current.delete(flush);
      if (current.size === 0) this.flushers.delete(relPath);
    };
  }

  flushEditors(relPath: string): void {
    const set = this.flushers.get(relPath);
    if (!set) return;
    for (const flush of [...set]) flush();
  }

  markPending(relPath: string): void {
    this.pending.add(relPath);
  }

  clearPending(relPath: string): void {
    this.pending.delete(relPath);
  }

  clearPendingWhere(predicate: (relPath: string) => boolean): void {
    for (const rel of this.pending) {
      if (predicate(rel)) this.pending.delete(rel);
    }
  }

  isPending(relPath: string): boolean {
    return this.pending.has(relPath);
  }

  hasTimer(relPath: string): boolean {
    return this.timers.has(relPath);
  }

  isInFlight(relPath: string): boolean {
    return this.inFlight.has(relPath);
  }

  schedule(relPath: string, delayMs: number, persist: (relPath: string) => void): void {
    if (this.timers.has(relPath)) return;
    this.timers.set(
      relPath,
      setTimeout(() => {
        this.timers.delete(relPath);
        persist(relPath);
      }, delayMs)
    );
  }

  cancelTimer(relPath: string): boolean {
    const timer = this.timers.get(relPath);
    if (!timer) return false;
    clearTimeout(timer);
    this.timers.delete(relPath);
    return true;
  }

  cancelTimersWhere(predicate: (relPath: string) => boolean): void {
    for (const [rel, timer] of this.timers.entries()) {
      if (predicate(rel)) {
        clearTimeout(timer);
        this.timers.delete(rel);
      }
    }
  }

  clearAllTimers(): void {
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
  }

  wasRecentlyWritten(relPath: string, windowMs = 3000): boolean {
    const at = this.lastLocalWrites.get(relPath);
    return Boolean(at && Date.now() - at < windowMs);
  }

  /** Persist a dirty tab safely, coalescing edits that arrive mid-write and acking collab hashes. */
  async saveTab(relPath: string, adapters: TabSaveAdapters): Promise<void> {
    if (relPath.toLowerCase().endsWith(".pdf")) return;
    this.cancelTimer(relPath);
    this.flushEditors(relPath);
    if (this.inFlight.has(relPath)) {
      this.queued.add(relPath);
      return;
    }
    const vaultPath = adapters.getVaultPath();
    const target = adapters.getTab(relPath);
    if (!target || !vaultPath || !target.dirty) return;

    const contentToSave = target.content;
    this.inFlight.add(relPath);
    this.lastLocalWrites.set(relPath, Date.now());
    try {
      await adapters.writeFile(vaultPath, relPath, contentToSave);
      this.lastLocalWrites.set(relPath, Date.now());
      adapters.ackCollabDiskSaved?.(vaultPath, relPath, contentToSave);
      adapters.onSaved?.(vaultPath, relPath, contentToSave);
    } catch (err) {
      adapters.onError?.(relPath, err);
    } finally {
      this.inFlight.delete(relPath);
    }

    const needImmediateResave = this.queued.delete(relPath);
    this.flushEditors(relPath);
    const current = adapters.getTab(relPath);
    const stillDirty = Boolean(current?.dirty || this.pending.has(relPath));
    if (stillDirty && !this.timers.has(relPath)) {
      if (needImmediateResave) {
        void this.saveTab(relPath, adapters);
      } else {
        this.schedule(relPath, SAVE_DEBOUNCE_MS, (rel) => void this.saveTab(rel, adapters));
      }
    } else if (!stillDirty) {
      adapters.onStatus?.(`Saved ${relPath}`);
    }
  }

  canReloadTab(relPath: string, dirty: boolean, windowMs = 3000): boolean {
    if (dirty) return false;
    if (this.pending.has(relPath) || this.inFlight.has(relPath)) return false;
    if (this.wasRecentlyWritten(relPath, windowMs)) return false;
    return !relPath.toLowerCase().endsWith(".pdf");
  }

  isSelfOnlyFsChange(
    paths: string[],
    vaultPath: string,
    existingFiles: Set<string>
  ): boolean {
    if (paths.length === 0 || !vaultPath) return false;
    const prefix = `${vaultPath.replace(/\\/g, "/").replace(/\/+$/, "")}/`;
    const now = Date.now();
    return paths.every((rawPath) => {
      const norm = rawPath.replace(/\\/g, "/");
      if (!norm.startsWith(prefix)) return false;
      const rel = norm.slice(prefix.length);
      if (!existingFiles.has(rel)) return false;
      if (this.inFlight.has(rel)) return true;
      const at = this.lastLocalWrites.get(rel);
      return Boolean(at && now - at < SELF_WRITE_WINDOW_MS);
    });
  }
}
