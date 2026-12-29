import { describe, expect, mock, test } from "bun:test";
import * as Y from "yjs";
import { TabSaveState, type TabDocRecord } from "../workspace/tabSaveState";

// Stub Tauri/SvelteKit virtual modules so `bun test` runs headlessly without Vite/Tauri.
mock.module("@tauri-apps/api/event", () => ({
  listen: async () => () => {},
}));
mock.module("$lib/api/collab", () => ({
  collabAckDiskSaved: async () => {},
  collabOpenDoc: async () => ({ updateB64: "" }),
  collabSendAwareness: async () => {},
  collabSendDocUpdate: async () => {},
  collabSendLivePreview: async () => {},
}));
mock.module("$lib/collab/collab.svelte", () => ({
  shareLocalPath: (_share: unknown, rel: string) => rel,
  upsertPresence: () => {},
}));

const {
  base64ToBytes,
  bytesToBase64,
  createShareLiveSession,
} = await import("./sessionCore");
import type { LiveSessionTransport } from "./sessionCore";
import { groupPendingApprovals } from "./pendingApprovals";

type DocUpdatePayload = { shareId: string; relPath: string; updateB64: string };
type AwarenessPayload = { shareId: string; relPath: string; senderId?: string; updateB64: string };
type PresencePayload = { shareId: string; relPath: string };

/**
 * In-memory two-device backend harness modeling:
 * - Each device's disk (`rn-sync` v2 single-actor store)
 * - Each device's `doc_registry` (`Y.Doc` per open file)
 * - Live `GossipMessage::DocUpdate` broadcast between online peers
 * - Single-actor boundary rules:
 *   1. Local `writeFile` NEVER calls `reconcile_synced_file` back into `doc_registry`.
 *   2. Remote `rn-sync` disk arrivals evict closed `doc_registry` entries instead of
 *      synthesizing competing Rust-clientID diffs.
 *   3. Active live collab (`both open`) ignores delayed `rn-sync` disk arrivals.
 */
class TwoDeviceHarness {
  readonly disk: Record<"A" | "B", Map<string, string>> = {
    A: new Map(),
    B: new Map(),
  };
  readonly registry: Record<"A" | "B", Map<string, Y.Doc>> = {
    A: new Map(),
    B: new Map(),
  };
  readonly openFiles: Record<"A" | "B", Set<string>> = {
    A: new Set(),
    B: new Set(),
  };
  readonly listeners: Record<"A" | "B", {
    docUpdate: Set<(p: DocUpdatePayload) => void>;
    awareness: Set<(p: AwarenessPayload) => void>;
    presence: Set<(p: PresencePayload) => void>;
  }> = {
    A: { docUpdate: new Set(), awareness: new Set(), presence: new Set() },
    B: { docUpdate: new Set(), awareness: new Set(), presence: new Set() },
  };
  /** Toggle to reproduce the old write_vault_file -> reconcile_synced_file echo bug. */
  simulateBuggyLocalReconcile = false;

  other(dev: "A" | "B"): "A" | "B" {
    return dev === "A" ? "B" : "A";
  }

  private getOrCreateDoc(dev: "A" | "B", rel: string): Y.Doc {
    let doc = this.registry[dev].get(rel);
    if (!doc) {
      doc = new Y.Doc();
      this.registry[dev].set(rel, doc);
    }
    return doc;
  }

  /** Simulate `rn-sync` v2 delivering a file written on `from` to `to`'s disk. */
  syncDisk(from: "A" | "B", rel: string): void {
    const to = this.other(from);
    const bytes = this.disk[from].get(rel);
    if (bytes === undefined) return;
    this.disk[to].set(rel, bytes);

    // Single-actor boundary in `reconcile_synced_file`:
    if (!this.openFiles[to].has(rel)) {
      // Closed file on `to`: evict cached doc_registry entry so disk is sole authority.
      this.registry[to].delete(rel);
      return;
    }
    if (this.openFiles[from].has(rel)) {
      // Active live collab: GossipMessage::DocUpdate is sole authority; ignore delayed disk sync.
      return;
    }
    // `to` has file open alone (offline/closed peer synced via rn-sync): reconcile into live doc.
    const doc = this.getOrCreateDoc(to, rel);
    const ytext = doc.getText("content");
    const cur = ytext.toString();
    if (cur === bytes) return;
    const beforeSv = Y.encodeStateVector(doc);
    doc.transact(() => {
      if (cur.length > 0) ytext.delete(0, cur.length);
      if (bytes.length > 0) ytext.insert(0, bytes);
    });
    const delta = Y.encodeStateAsUpdate(doc, beforeSv);
    const payload: DocUpdatePayload = {
      shareId: "share-1",
      relPath: rel,
      updateB64: bytesToBase64(delta),
    };
    for (const fn of this.listeners[to].docUpdate) fn(payload);
  }

  /** Simulate `write_vault_file` on `dev`. */
  async writeFile(dev: "A" | "B", rel: string, content: string, delayMs = 0): Promise<void> {
    if (delayMs > 0) {
      await new Promise((r) => setTimeout(r, delayMs));
    }
    this.disk[dev].set(rel, content);
    if (this.simulateBuggyLocalReconcile) {
      // Old buggy behavior: diff disk back into doc_registry under Rust's clientID and echo!
      const doc = this.getOrCreateDoc(dev, rel);
      const ytext = doc.getText("content");
      const cur = ytext.toString();
      if (cur !== content) {
        const beforeSv = Y.encodeStateVector(doc);
        let prefix = 0;
        while (prefix < cur.length && prefix < content.length && cur[prefix] === content[prefix]) {
          prefix++;
        }
        doc.transact(() => {
          if (cur.length > prefix) ytext.delete(prefix, cur.length - prefix);
          if (content.length > prefix) ytext.insert(prefix, content.slice(prefix));
        });
        const delta = Y.encodeStateAsUpdate(doc, beforeSv);
        const payload: DocUpdatePayload = {
          shareId: "share-1",
          relPath: rel,
          updateB64: bytesToBase64(delta),
        };
        for (const fn of this.listeners[dev].docUpdate) fn(payload);
      }
    }
  }

  transportFor(dev: "A" | "B"): LiveSessionTransport {
    const peer = this.other(dev);
    return {
      openDoc: async (_vp, _sid, shareRel, seedContent) => {
        this.openFiles[dev].add(shareRel);
        const doc = this.getOrCreateDoc(dev, shareRel);
        // Simulate CollabDocSync from peer (only if peer has live doc or disk).
        const peerDoc = this.registry[peer].get(shareRel);
        if (peerDoc && peerDoc.getText("content").toString().length > 0) {
          Y.applyUpdate(doc, Y.encodeStateAsUpdate(peerDoc));
        } else if (doc.getText("content").toString().length === 0 && seedContent.length > 0) {
          doc.getText("content").insert(0, seedContent);
        }
        return { updateB64: bytesToBase64(Y.encodeStateAsUpdate(doc)) };
      },
      sendDocUpdate: async (_vp, shareRel, shareId, updateB64) => {
        const bytes = base64ToBytes(updateB64);
        const localDoc = this.getOrCreateDoc(dev, shareRel);
        Y.applyUpdate(localDoc, bytes);
        // Broadcast to online peer
        const peerDoc = this.getOrCreateDoc(peer, shareRel);
        Y.applyUpdate(peerDoc, bytes);
        const payload: DocUpdatePayload = { shareId, relPath: shareRel, updateB64 };
        for (const fn of this.listeners[peer].docUpdate) fn(payload);
      },
      sendAwareness: async () => {},
      ackDiskSaved: async () => {},
      listenDocUpdate: async (handler) => {
        this.listeners[dev].docUpdate.add(handler);
        return () => this.listeners[dev].docUpdate.delete(handler);
      },
      listenAwareness: async (handler) => {
        this.listeners[dev].awareness.add(handler);
        return () => this.listeners[dev].awareness.delete(handler);
      },
      listenPresence: async (handler) => {
        this.listeners[dev].presence.add(handler);
        return () => this.listeners[dev].presence.delete(handler);
      },
    };
  }
}

describe("UI live collab + autosave + sync race conditions", () => {
  test("continuous typing during autosave never duplicates characters at caret", async () => {
    const harness = new TwoDeviceHarness();
    const saveState = new TabSaveState();
    const rel = "typing.md";
    const tab: TabDocRecord = { relPath: rel, content: "", savedContent: "", dirty: false };

    const session = createShareLiveSession({
      vaultPath: "/vault",
      relPath: rel,
      shareId: "share-1",
      shareRel: rel,
      shareSnapshot: null,
      user: { name: "PC", nodeId: "node-a" },
      docCoalesceMs: 60,
      transport: harness.transportFor("A"),
    });
    await session.start("");
    const ytext = session.ydoc.getText("content");

    const typed = "The quick brown fox jumps over the lazy dog!";
    const savePromises: Promise<void>[] = [];

    for (let i = 0; i < typed.length; i++) {
      ytext.insert(ytext.length, typed[i]);
      tab.content = ytext.toString();
      tab.dirty = tab.content !== tab.savedContent;

      // Trigger autosave mid-typing while 60ms Yjs update coalesce buffer still holds latest chars
      if (i > 0 && i % 7 === 0) {
        savePromises.push(
          saveState.saveTab(rel, {
            getVaultPath: () => "/vault",
            getTab: () => tab,
            writeFile: async (_vp, r, content) => {
              await harness.writeFile("A", r, content, 15);
            },
            onSaved: (_vp, _r, content) => {
              tab.savedContent = content;
              tab.dirty = tab.content !== content;
            },
          })
        );
      }
      await new Promise((r) => setTimeout(r, 5));
    }

    session.flushUpdates();
    await Promise.all(savePromises);
    // Final save for any trailing edits
    await saveState.saveTab(rel, {
      getVaultPath: () => "/vault",
      getTab: () => tab,
      writeFile: async (_vp, r, content) => {
        await harness.writeFile("A", r, content);
      },
      onSaved: (_vp, _r, content) => {
        tab.savedContent = content;
        tab.dirty = tab.content !== content;
      },
    });

    expect(ytext.toString()).toBe(typed);
    expect(harness.disk.A.get(rel)).toBe(typed);
    session.stop();
  });

  test("reproduces old bug: local reconcile during coalesced typing duplicates chars", async () => {
    const harness = new TwoDeviceHarness();
    harness.simulateBuggyLocalReconcile = true;
    const rel = "bug-repro.md";

    const session = createShareLiveSession({
      vaultPath: "/vault",
      relPath: rel,
      shareId: "share-1",
      shareRel: rel,
      shareSnapshot: null,
      user: { name: "PC", nodeId: "node-a" },
      docCoalesceMs: 60,
      transport: harness.transportFor("A"),
    });
    await session.start("");
    const ytext = session.ydoc.getText("content");
    ytext.insert(0, "abc");
    // Before 60ms coalesce flushes to Rust doc_registry, autosave writes "abc"
    await harness.writeFile("A", rel, "abc");
    // With the old buggy reconcile_synced_file on write_vault_file, Rust echoed "abc" under a 2nd clientID!
    expect(ytext.toString()).not.toBe("abc");
    session.stop();
  });

  test("new file edited on A, closed while B is online, then opened & edited on B never duplicates text or lines", async () => {
    const harness = new TwoDeviceHarness();
    const rel = "brand-new.md";
    harness.disk.A.set(rel, "");
    harness.disk.B.set(rel, "");

    // Device A opens brand-new file while B is online (with file closed on B)
    const sessionA = createShareLiveSession({
      vaultPath: "/vault",
      relPath: rel,
      shareId: "share-1",
      shareRel: rel,
      shareSnapshot: null,
      user: { name: "PC", nodeId: "node-a" },
      docCoalesceMs: 10,
      transport: harness.transportFor("A"),
    });
    await sessionA.start("");
    const yA = sessionA.ydoc.getText("content");

    // A types line 1, autosaves, syncs to B
    yA.insert(0, "First line from PC");
    await harness.writeFile("A", rel, yA.toString());
    harness.syncDisk("A", rel);

    // A edits more lines, autosaves, closes file
    yA.insert(yA.length, "\nSecond line from PC\nThird line");
    sessionA.flushUpdates();
    await harness.writeFile("A", rel, yA.toString());
    harness.syncDisk("A", rel);
    sessionA.stop();
    harness.openFiles.A.delete(rel);
    // Simulate A closing file cleanly (disk is committed)
    harness.registry.A.delete(rel);

    // Now Device B opens the file from disk
    const seedB = harness.disk.B.get(rel) ?? "";
    expect(seedB).toBe("First line from PC\nSecond line from PC\nThird line");

    const sessionB = createShareLiveSession({
      vaultPath: "/vault",
      relPath: rel,
      shareId: "share-1",
      shareRel: rel,
      shareSnapshot: null,
      user: { name: "Android", nodeId: "node-b" },
      docCoalesceMs: 10,
      transport: harness.transportFor("B"),
    });
    await sessionB.start(seedB);
    const yB = sessionB.ydoc.getText("content");
    expect(yB.toString()).toBe("First line from PC\nSecond line from PC\nThird line");

    // Device B adds new lines and edits — must never duplicate lines
    yB.insert(yB.length, "\nFourth line from Android\nFifth line from Android");
    sessionB.flushUpdates();
    await harness.writeFile("B", rel, yB.toString());
    harness.syncDisk("B", rel);

    expect(yB.toString()).toBe(
      "First line from PC\nSecond line from PC\nThird line\nFourth line from Android\nFifth line from Android"
    );
    expect(harness.disk.A.get(rel)).toBe(yB.toString());
    sessionB.stop();
  });

  test("simultaneous live collab on A and B with staggered autosaves converges with zero duplication", async () => {
    const harness = new TwoDeviceHarness();
    const rel = "live-both.md";
    harness.disk.A.set(rel, "Header\n");
    harness.disk.B.set(rel, "Header\n");

    const sessionA = createShareLiveSession({
      vaultPath: "/vault",
      relPath: rel,
      shareId: "share-1",
      shareRel: rel,
      shareSnapshot: null,
      user: { name: "PC", nodeId: "node-a" },
      docCoalesceMs: 0,
      transport: harness.transportFor("A"),
    });
    const sessionB = createShareLiveSession({
      vaultPath: "/vault",
      relPath: rel,
      shareId: "share-1",
      shareRel: rel,
      shareSnapshot: null,
      user: { name: "Android", nodeId: "node-b" },
      docCoalesceMs: 0,
      transport: harness.transportFor("B"),
    });

    await sessionA.start("Header\n");
    await sessionB.start("Header\n");

    const yA = sessionA.ydoc.getText("content");
    const yB = sessionB.ydoc.getText("content");

    // A types, saves an intermediate snapshot, then B types while A's delayed disk sync arrives
    yA.insert(yA.length, "Line from A\n");
    await harness.writeFile("A", rel, yA.toString());

    yB.insert(yB.length, "Line from B\n");
    // Delayed rn-sync of A's earlier snapshot arrives on B while live collab is active
    harness.syncDisk("A", rel);

    await harness.writeFile("B", rel, yB.toString());
    harness.syncDisk("B", rel);

    expect(yA.toString()).toBe(yB.toString());
    expect(yA.toString()).toBe("Header\nLine from A\nLine from B\n");

    sessionA.stop();
    sessionB.stop();
  });

  test("TabSaveState queues mid-write edits and blocks self-write reload", async () => {
    const saveState = new TabSaveState();
    const rel = "queued.md";
    const tab: TabDocRecord = { relPath: rel, content: "v1", savedContent: "", dirty: true };
    const written: string[] = [];

    let releaseFirstWrite!: () => void;
    const firstWriteStarted = new Promise<void>((r) => {
      releaseFirstWrite = r;
    });
    let resolveWrite!: () => void;
    const writeGate = new Promise<void>((r) => {
      resolveWrite = r;
    });

    const p1 = saveState.saveTab(rel, {
      getVaultPath: () => "/vault",
      getTab: () => tab,
      writeFile: async (_vp, _r, content) => {
        written.push(content);
        if (written.length === 1) {
          releaseFirstWrite();
          await writeGate;
        }
      },
      onSaved: (_vp, _r, content) => {
        tab.savedContent = content;
        tab.dirty = tab.content !== content;
      },
    });

    await firstWriteStarted;
    // While write #1 ("v1") is in flight, user edits to "v1-more"
    tab.content = "v1-more";
    tab.dirty = true;
    expect(saveState.canReloadTab(rel, tab.dirty)).toBe(false);

    // Triggering another save while in-flight queues an immediate re-save
    await saveState.saveTab(rel, {
      getVaultPath: () => "/vault",
      getTab: () => tab,
      writeFile: async () => {},
    });

    resolveWrite();
    await p1;
    // Allow queued resave microtask to complete
    await new Promise((r) => setTimeout(r, 20));

    expect(written).toEqual(["v1", "v1-more"]);
    expect(tab.savedContent).toBe("v1-more");
    expect(tab.dirty).toBe(false);
    // Recently written locally: must block vault-fs-changed reload echo
    expect(saveState.canReloadTab(rel, false, 3000)).toBe(false);
  });
});

describe("Pending approval grouping & restart dedup", () => {
  test("groups 17/28 mass delete with folder breakdown and groups whole-folder delete approvals", () => {
    const grouped = groupPendingApprovals([
      {
        id: "mass-delete-__vault__",
        kind: "mass_delete",
        file_id: "__vault__",
        peer_id: null,
        payload_json: JSON.stringify({
          deleted: 17,
          total: 28,
          folders: [
            { folder: "archive/2025", count: 15 },
            { folder: "(root)", count: 2 },
          ],
          samplePaths: ["archive/2025/a.md"],
        }),
        created_at_ms: 1000,
      },
      {
        id: "d1",
        kind: "delete_approval",
        file_id: "f1",
        peer_id: "peer-a",
        payload_json: JSON.stringify({ relPath: "notes/old/a.md" }),
        created_at_ms: 1001,
      },
      {
        id: "d2",
        kind: "delete_approval",
        file_id: "f2",
        peer_id: "peer-a",
        payload_json: JSON.stringify({ relPath: "notes/old/b.md" }),
        created_at_ms: 1002,
      },
      {
        id: "d3",
        kind: "delete_approval",
        file_id: "f3",
        peer_id: "peer-a",
        payload_json: JSON.stringify({ relPath: "notes/single.md" }),
        created_at_ms: 1003,
      },
    ]);

    expect(grouped.massDeletes).toHaveLength(1);
    expect(grouped.massDeletes[0].deleted).toBe(17);
    expect(grouped.massDeletes[0].total).toBe(28);
    expect(grouped.massDeletes[0].folders[0]).toEqual({ folder: "archive/2025", count: 15 });

    expect(grouped.folderDeletes).toHaveLength(1);
    expect(grouped.folderDeletes[0].folder).toBe("notes/old");
    expect(grouped.folderDeletes[0].count).toBe(2);

    expect(grouped.fileDeletes).toHaveLength(1);
    expect(grouped.fileDeletes[0].relPath).toBe("notes/single.md");
  });

  test("A edits -> B gets it -> B adds new line -> B reopens/restarts 3x never duplicates B's line", async () => {
    const peerADoc = new Y.Doc();
    peerADoc.getText("content").insert(0, "line1\nfrom A");

    const makeTransport = () => ({
      openDoc: async (_v: string, _s: string, _r: string, _seed: string) => ({
        updateB64: bytesToBase64(Y.encodeStateAsUpdate(peerADoc)),
      }),
      sendDocUpdate: async (_v: string, _r: string, _s: string, updateB64: string) => {
        Y.applyUpdate(peerADoc, base64ToBytes(updateB64), "remote");
      },
      sendAwareness: async () => {},
      ackDiskSaved: async () => {},
      listenDocUpdate: async () => () => {},
      listenAwareness: async () => () => {},
      listenPresence: async () => () => {},
    });

    const s1 = createShareLiveSession({
      vaultPath: "/v",
      relPath: "note.md",
      shareId: "s1",
      shareRel: "note.md",
      shareSnapshot: null,
      user: { name: "B", nodeId: "node-b" },
      docCoalesceMs: 0,
      transport: makeTransport(),
    });
    expect(await s1.start("line1")).toBe(true);
    const ytext1 = s1.ydoc.getText("content");
    expect(ytext1.toString()).toBe("line1\nfrom A");
    s1.ydoc.transact(() => {
      ytext1.insert(ytext1.length, "\nfrom B");
    }, "local");
    s1.flushUpdates();
    s1.stop();
    expect(peerADoc.getText("content").toString()).toBe("line1\nfrom A\nfrom B");

    for (let round = 0; round < 3; round++) {
      const sNext = createShareLiveSession({
        vaultPath: "/v",
        relPath: "note.md",
        shareId: "s1",
        shareRel: "note.md",
        shareSnapshot: null,
        user: { name: "B", nodeId: "node-b" },
        docCoalesceMs: 0,
        transport: makeTransport(),
      });
      expect(await sNext.start("line1\nfrom A\nfrom B")).toBe(true);
      const text = sNext.ydoc.getText("content").toString();
      expect(text).toBe("line1\nfrom A\nfrom B");
      expect(text.split("from B").length - 1).toBe(1);
      sNext.stop();
    }
    expect(peerADoc.getText("content").toString()).toBe("line1\nfrom A\nfrom B");
  });
});
