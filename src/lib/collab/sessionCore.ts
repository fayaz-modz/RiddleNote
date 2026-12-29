import { listen } from "@tauri-apps/api/event";
import * as Y from "yjs";
import {
  Awareness,
  applyAwarenessUpdate,
  encodeAwarenessUpdate,
  removeAwarenessStates,
} from "y-protocols/awareness";
import {
  collabAckDiskSaved,
  collabOpenDoc,
  collabSendAwareness,
  collabSendDocUpdate,
  collabSendLivePreview,
} from "$lib/api/collab";
import { shareLocalPath, upsertPresence } from "$lib/collab/collab.svelte";
import type { ShareEntry } from "$lib/types";

export function bytesToBase64(bytes: Uint8Array): string {
  let out = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    out += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(out);
}

export function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export interface LiveSessionTransport {
  openDoc: (
    vaultPath: string,
    shareId: string,
    shareRel: string,
    seedContent: string,
    seedIsDirty?: boolean
  ) => Promise<{ updateB64: string }>;
  sendDocUpdate: (
    vaultPath: string,
    shareRel: string,
    shareId: string,
    updateB64: string
  ) => Promise<void>;
  sendAwareness: (
    vaultPath: string,
    shareRel: string,
    shareId: string,
    updateB64: string
  ) => Promise<void>;
  sendLivePreview?: (
    vaultPath: string,
    shareRel: string,
    shareId: string,
    payloadJson: string
  ) => Promise<void>;
  ackDiskSaved: (
    vaultPath: string,
    shareId: string,
    shareRel: string,
    content: string
  ) => Promise<void>;
  listenDocUpdate: (
    handler: (payload: { shareId: string; relPath: string; updateB64: string }) => void
  ) => Promise<() => void>;
  listenAwareness: (
    handler: (payload: {
      shareId: string;
      relPath: string;
      senderId?: string;
      updateB64: string;
    }) => void
  ) => Promise<() => void>;
  listenLivePreview?: (
    handler: (payload: {
      shareId: string;
      relPath: string;
      senderId?: string;
      payloadJson: string;
    }) => void
  ) => Promise<() => void>;
  listenPresence: (
    handler: (payload: { shareId: string; relPath: string }) => void
  ) => Promise<() => void>;
  onPresenceUpdate?: (info: {
    shareId: string;
    relPath: string;
    senderId: string;
    senderName: string;
  }) => void;
}

const defaultTransport: LiveSessionTransport = {
  openDoc: collabOpenDoc,
  sendDocUpdate: collabSendDocUpdate,
  sendAwareness: collabSendAwareness,
  sendLivePreview: collabSendLivePreview,
  ackDiskSaved: collabAckDiskSaved,
  listenDocUpdate: (handler) =>
    listen<{ shareId: string; relPath: string; updateB64: string }>(
      "collab-doc-update",
      (ev) => handler(ev.payload)
    ),
  listenAwareness: (handler) =>
    listen<{
      shareId: string;
      relPath: string;
      senderId?: string;
      updateB64: string;
    }>("collab-awareness", (ev) => handler(ev.payload)),
  listenLivePreview: (handler) =>
    listen<{
      shareId: string;
      relPath: string;
      senderId?: string;
      payloadJson: string;
    }>("collab-live-preview", (ev) => handler(ev.payload)),
  listenPresence: (handler) =>
    listen<{ shareId: string; relPath: string }>("collab-presence", (ev) =>
      handler(ev.payload)
    ),
  onPresenceUpdate: upsertPresence,
};

export interface ShareLiveSessionOptions {
  vaultPath: string;
  relPath: string;
  shareId: string;
  shareRel: string;
  shareSnapshot: ShareEntry | null;
  user: Record<string, unknown>;
  /** Coalesce window for outbound Y.Doc updates in ms (0 sends immediately). */
  docCoalesceMs?: number;
  transport?: LiveSessionTransport;
}

export interface ShareLiveSession {
  shareId: string;
  shareRel: string;
  ydoc: Y.Doc;
  awareness: Awareness;
  ready: Promise<boolean>;
  isStopped: () => boolean;
  start: (seedContent: string, seedIsDirty?: boolean) => Promise<boolean>;
  sendUpdate: (update: Uint8Array) => void;
  sendAwareness: (update: Uint8Array) => void;
  sendPreview: (patch: unknown | null) => void;
  onPreview: (handler: (clientId: number, patch: unknown | null) => void) => () => void;
  ackDiskSaved: (content: string) => void;
  onError: (handler: (err: unknown) => void) => () => void;
  onReconnect: (handler: () => void) => () => void;
  broadcastAwareness: () => void;
  flushUpdates: () => void;
  stop: () => void;
}

export function createShareLiveSession(opts: ShareLiveSessionOptions): ShareLiveSession {
  const { vaultPath, relPath, shareId, shareRel, shareSnapshot } = opts;
  const docCoalesceMs = opts.docCoalesceMs ?? 60;
  const transport = opts.transport ?? defaultTransport;

  const ydoc = new Y.Doc();
  const awareness = new Awareness(ydoc);
  awareness.setLocalStateField("user", opts.user);

  let stopped = false;
  let started = false;
  let attached = false;
  const unlisteners: Array<() => void> = [];
  const errorListeners = new Set<(err: unknown) => void>();
  const reconnectListeners = new Set<() => void>();
  const previewListeners = new Set<(clientId: number, patch: unknown | null) => void>();
  const lastPreviewJsonByClient = new Map<number, string>();

  const emitError = (label: string, err: unknown) => {
    console.warn(`[rn:collab:${relPath}] ${label}`, err);
    for (const fn of errorListeners) {
      try {
        fn(err);
      } catch {
        // isolate listener error
      }
    }
  };

  const matchesPath = (eventShareId: string, eventRelPath: string): boolean => {
    if (eventShareId !== shareId) return false;
    if (eventRelPath === shareRel) return true;
    return Boolean(shareSnapshot && shareLocalPath(shareSnapshot, eventRelPath) === relPath);
  };

  let pendingYUpdates: Uint8Array[] = [];
  let yUpdateTimer: ReturnType<typeof setTimeout> | null = null;

  const dispatchDocUpdate = (update: Uint8Array) => {
    if (update.byteLength === 0) return;
    void transport
      .sendDocUpdate(vaultPath, shareRel, shareId, bytesToBase64(update))
      .catch((err) => emitError("failed to send DocUpdate", err));
  };

  const flushUpdates = () => {
    if (yUpdateTimer) {
      clearTimeout(yUpdateTimer);
      yUpdateTimer = null;
    }
    if (pendingYUpdates.length === 0) return;
    const merged =
      pendingYUpdates.length === 1
        ? pendingYUpdates[0]
        : Y.mergeUpdates(pendingYUpdates);
    pendingYUpdates = [];
    dispatchDocUpdate(merged);
  };

  const sendUpdate = (update: Uint8Array) => {
    if (stopped || update.byteLength === 0) return;
    if (docCoalesceMs <= 0) {
      dispatchDocUpdate(update);
      return;
    }
    pendingYUpdates.push(update);
    if (!yUpdateTimer) {
      yUpdateTimer = setTimeout(flushUpdates, docCoalesceMs);
    }
  };

  // 1-slot latest-wins IPC gate so rapid pointer/preview updates never pile up across IPC.
  let awarenessInFlight = false;
  let pendingAwareness: Uint8Array | null = null;

  const pumpAwareness = () => {
    if (stopped || awarenessInFlight || !pendingAwareness) return;
    const next = pendingAwareness;
    pendingAwareness = null;
    awarenessInFlight = true;
    void transport
      .sendAwareness(vaultPath, shareRel, shareId, bytesToBase64(next))
      .catch((err) => emitError("failed to send Awareness", err))
      .finally(() => {
        awarenessInFlight = false;
        if (pendingAwareness && !stopped) pumpAwareness();
      });
  };

  const sendAwareness = (update: Uint8Array) => {
    if (stopped || update.byteLength === 0) return;
    pendingAwareness = update;
    pumpAwareness();
  };

  // Dedicated 1-slot latest-wins IPC gate for lossless ephemeral LivePreview
  // frames (exact elements, zero Y.Doc, zero dirty flag, zero datagram MTU cap).
  let previewInFlight = false;
  let pendingPreviewJson: string | null = null;

  const pumpPreview = () => {
    if (stopped || previewInFlight || pendingPreviewJson === null || !transport.sendLivePreview) {
      return;
    }
    const next = pendingPreviewJson;
    pendingPreviewJson = null;
    previewInFlight = true;
    void transport
      .sendLivePreview(vaultPath, shareRel, shareId, next)
      .catch((err) => emitError("failed to send LivePreview", err))
      .finally(() => {
        previewInFlight = false;
        if (pendingPreviewJson !== null && !stopped) pumpPreview();
      });
  };

  const dispatchPreview = (patch: unknown | null) => {
    if (stopped) return;
    if (!transport.sendLivePreview) {
      awareness.setLocalStateField("preview", patch);
      return;
    }
    pendingPreviewJson = JSON.stringify({ c: ydoc.clientID, p: patch });
    pumpPreview();
  };

  const emitPreview = (cid: number, patch: unknown | null) => {
    if (previewListeners.size === 0 || cid === ydoc.clientID) return;
    const sig = patch === null ? "null" : JSON.stringify(patch);
    if (lastPreviewJsonByClient.get(cid) === sig) return;
    if (patch === null) lastPreviewJsonByClient.delete(cid);
    else lastPreviewJsonByClient.set(cid, sig);
    for (const fn of previewListeners) {
      try {
        fn(cid, patch);
      } catch (err) {
        emitError("preview listener threw", err);
      }
    }
  };

  const broadcastAwareness = () => {
    if (stopped) return;
    sendAwareness(encodeAwarenessUpdate(awareness, [ydoc.clientID]));
  };

  const onDocUpdate = (update: Uint8Array, origin: unknown) => {
    if (origin === "remote" || stopped) return;
    sendUpdate(update);
  };

  const notifyPreviewListeners = (changed: number[]) => {
    if (previewListeners.size === 0) return;
    const states = awareness.getStates();
    for (const cid of changed) {
      if (cid === ydoc.clientID) continue;
      const st = states.get(cid) as { preview?: unknown } | undefined;
      if (st && "preview" in st) {
        emitPreview(cid, st.preview ?? null);
      }
    }
  };

  const onAwarenessUpdate = (
    changes: { added: number[]; updated: number[]; removed: number[] },
    origin: unknown
  ) => {
    const changed = changes.added.concat(changes.updated, changes.removed);
    if (origin === "remote") {
      notifyPreviewListeners(changed);
      return;
    }
    if (stopped || changed.length === 0) return;
    sendAwareness(encodeAwarenessUpdate(awareness, changed));
  };

  const resyncSession = () => {
    if (stopped) return;
    try {
      dispatchDocUpdate(Y.encodeStateAsUpdate(ydoc));
      broadcastAwareness();
    } catch (err) {
      emitError("failed to resync on reconnect", err);
    }
    for (const fn of reconnectListeners) {
      try {
        fn();
      } catch (err) {
        emitError("reconnect listener threw", err);
      }
    }
  };

  const evictedClients = new Set<number>();

  const evictStaleClients = (beforeClients: Set<number>) => {
    const states = awareness.getStates();
    // Immediately drop any delayed datagram resurrecting an already-evicted clientID.
    const resurrected: number[] = [];
    for (const cid of states.keys()) {
      if (cid !== ydoc.clientID && evictedClients.has(cid)) {
        resurrected.push(cid);
      }
    }
    const newestByNode = new Map<string, number>();
    for (const [cid, st] of states) {
      if (cid === ydoc.clientID || evictedClients.has(cid)) continue;
      const nid = (st as { user?: { nodeId?: string } })?.user?.nodeId;
      if (!nid) continue;
      const prev = newestByNode.get(nid);
      if (prev === undefined || !beforeClients.has(cid)) {
        newestByNode.set(nid, cid);
      }
    }
    const staleIds: number[] = [...resurrected];
    for (const [cid, st] of states) {
      if (cid === ydoc.clientID || evictedClients.has(cid)) continue;
      const nid = (st as { user?: { nodeId?: string } })?.user?.nodeId;
      if (nid && newestByNode.get(nid) !== cid) {
        staleIds.push(cid);
        evictedClients.add(cid);
      }
    }
    if (staleIds.length > 0) {
      removeAwarenessStates(awareness, staleIds, "remote");
    }
  };

  const registerUnlisten = (fn: () => void) => {
    if (stopped) {
      fn();
      return;
    }
    unlisteners.push(fn);
  };

  let resolveReady: (ok: boolean) => void = () => {};
  const ready = new Promise<boolean>((resolve) => {
    resolveReady = resolve;
  });

  const onOnline = () => resyncSession();
  const onVisibility = () => {
    if (typeof document !== "undefined" && !document.hidden) resyncSession();
  };

  ydoc.on("update", onDocUpdate);
  awareness.on("update", onAwarenessUpdate);

  const start = async (seedContent: string, seedIsDirty = false): Promise<boolean> => {
    if (started) return ready;
    started = true;
    try {
      const init = await transport.openDoc(
        vaultPath,
        shareId,
        shareRel,
        seedContent,
        seedIsDirty
      );
      if (stopped) {
        resolveReady(false);
        return false;
      }
      if (init.updateB64) {
        try {
          Y.applyUpdate(ydoc, base64ToBytes(init.updateB64), "remote");
        } catch (err) {
          emitError("failed to apply initial Yjs snapshot", err);
        }
      }

      const [unUpdate, unAwareness, unPresence] = await Promise.all([
        transport.listenDocUpdate((payload) => {
          if (stopped || !matchesPath(payload.shareId, payload.relPath)) return;
          try {
            Y.applyUpdate(ydoc, base64ToBytes(payload.updateB64), "remote");
          } catch (err) {
            emitError("failed to apply remote DocUpdate", err);
          }
        }),
        transport.listenAwareness((payload) => {
          if (stopped || !matchesPath(payload.shareId, payload.relPath)) return;
          try {
            const beforeClients = new Set(awareness.getStates().keys());
            applyAwarenessUpdate(awareness, base64ToBytes(payload.updateB64), "remote");
            evictStaleClients(beforeClients);
            if (payload.senderId && transport.onPresenceUpdate) {
              let activeName = "";
              let hasActive = false;
              for (const [cid, st] of awareness.getStates()) {
                if (cid === ydoc.clientID) continue;
                const user = (st as { user?: { nodeId?: string; name?: string } })?.user;
                if (user?.nodeId === payload.senderId) {
                  hasActive = true;
                  activeName = user.name || "";
                  break;
                }
              }
              transport.onPresenceUpdate({
                shareId,
                relPath: hasActive ? shareRel : "",
                senderId: payload.senderId,
                senderName: activeName,
              });
            }
          } catch (err) {
            emitError("failed to apply remote Awareness update", err);
          }
        }),
        transport.listenPresence((payload) => {
          if (stopped || !matchesPath(payload.shareId, payload.relPath)) return;
          resyncSession();
        }),
      ]);

      const unlistenPreview = transport.listenLivePreview
        ? await transport.listenLivePreview((payload) => {
            if (stopped || !matchesPath(payload.shareId, payload.relPath)) return;
            try {
              const parsed = JSON.parse(payload.payloadJson) as { c?: unknown; p?: unknown };
              if (typeof parsed?.c !== "number") return;
              emitPreview(parsed.c, parsed.p ?? null);
            } catch (err) {
              emitError("failed to parse remote LivePreview", err);
            }
          })
        : () => {};

      registerUnlisten(unUpdate);
      registerUnlisten(unAwareness);
      registerUnlisten(unPresence);
      registerUnlisten(unlistenPreview);
      if (stopped) {
        resolveReady(false);
        return false;
      }

      if (typeof window !== "undefined") {
        window.addEventListener("online", onOnline);
        document.addEventListener("visibilitychange", onVisibility);
      }

      attached = true;
      broadcastAwareness();
      resolveReady(true);
      return true;
    } catch (err) {
      emitError("failed to start live collab session", err);
      resolveReady(false);
      return false;
    }
  };

  const stop = () => {
    if (stopped) return;
    stopped = true;
    pendingAwareness = null;
    pendingPreviewJson = null;
    if (typeof window !== "undefined") {
      window.removeEventListener("online", onOnline);
      document.removeEventListener("visibilitychange", onVisibility);
    }
    flushUpdates();
    if (attached) {
      awareness.setLocalState(null);
      const removeBytes = encodeAwarenessUpdate(awareness, [ydoc.clientID]);
      void transport
        .sendAwareness(vaultPath, shareRel, shareId, bytesToBase64(removeBytes))
        .catch(() => {});
    }
    ydoc.off("update", onDocUpdate);
    awareness.off("update", onAwarenessUpdate);
    for (const un of unlisteners.splice(0)) {
      try {
        un();
      } catch {
        // ignore unlisten error
      }
    }
    errorListeners.clear();
    reconnectListeners.clear();
    previewListeners.clear();
    lastPreviewJsonByClient.clear();
    awareness.destroy();
    ydoc.destroy();
  };

  return {
    shareId,
    shareRel,
    ydoc,
    awareness,
    ready,
    isStopped: () => stopped,
    start,
    sendUpdate,
    sendAwareness,
    sendPreview(patch: unknown | null) {
      dispatchPreview(patch);
    },
    onPreview(handler) {
      previewListeners.add(handler);
      return () => previewListeners.delete(handler);
    },
    ackDiskSaved(content: string) {
      if (stopped) return;
      void transport
        .ackDiskSaved(vaultPath, shareId, shareRel, content)
        .catch((err) => emitError("failed to ack disk save", err));
    },
    onError(handler) {
      errorListeners.add(handler);
      return () => errorListeners.delete(handler);
    },
    onReconnect(handler) {
      reconnectListeners.add(handler);
      return () => reconnectListeners.delete(handler);
    },
    broadcastAwareness,
    flushUpdates,
    stop,
  };
}
