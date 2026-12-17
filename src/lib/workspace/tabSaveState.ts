/**
 * The save state machine for open note tabs: debounce timers, in-flight and
 * queued saves, editor flushers, pending-edit bookkeeping, and the
 * self-write suppression window used to tell our own writes apart from
 * external filesystem changes.
 *
 * The module carries state only. The Workspace remains the caller that
 * performs the file IO (writeVaultFile / readVaultFile) and owns the tab
 * list; `persistTab` and `reloadCleanTabs` read and write this state, so
 * every ordering invariant (flush before write, never reload a dirty /
 * pending / in-flight tab) lives here rather than in each caller.
 */

export const SAVE_DEBOUNCE_MS = 1000;
export const SELF_WRITE_WINDOW_MS = 1500;

export class TabSaveState {
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly inFlight = new Set<string>();
  private readonly queued = new Set<string>();
  private readonly lastLocalWrites = new Map<string, number>();
  private readonly pending = new Set<string>();
  private readonly flushers = new Map<string, Set<() => void>>();

  /** Register an editor flush callback for a path; returns its unregister. */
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

  isPending(relPath: string): boolean {
    return this.pending.has(relPath);
  }

  hasTimer(relPath: string): boolean {
    return this.timers.has(relPath);
  }

  isInFlight(relPath: string): boolean {
    return this.inFlight.has(relPath);
  }

  /** Schedule `persistTab(relPath)` after `delay` ms unless already scheduled. */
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

  /** Cancel a scheduled save and return whether it was pending. */
  cancelTimer(relPath: string): boolean {
    const timer = this.timers.get(relPath);
    if (!timer) return false;
    clearTimeout(timer);
    this.timers.delete(relPath);
    return true;
  }

  /** Cancel timers for paths matching `predicate` (deleted entries). */
  cancelTimersWhere(predicate: (relPath: string) => boolean): void {
    for (const [rel, timer] of this.timers.entries()) {
      if (predicate(rel)) {
        clearTimeout(timer);
        this.timers.delete(rel);
      }
    }
  }

  /** Clear every timer (workspace destroy). */
  clearAllTimers(): void {
    for (const timer of this.timers.values()) clearTimeout(timer);
  }

  beginSave(relPath: string): void {
    this.inFlight.add(relPath);
    this.lastLocalWrites.set(relPath, Date.now());
  }

  recordWrite(relPath: string): void {
    this.lastLocalWrites.set(relPath, Date.now());
  }

  wasRecentlyWritten(relPath: string, windowMs = 3000): boolean {
    const at = this.lastLocalWrites.get(relPath);
    return Boolean(at && Date.now() - at < windowMs);
  }

  endSave(relPath: string): void {
    this.inFlight.delete(relPath);
  }

  queueWhileInFlight(relPath: string): void {
    this.queued.add(relPath);
  }

  takeQueuedResave(relPath: string): boolean {
    return this.queued.delete(relPath);
  }

  /** Whether a filesystem change event looks like our own recent write. */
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
