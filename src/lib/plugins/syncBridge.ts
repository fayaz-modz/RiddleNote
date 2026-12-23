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
} from "$lib/api/collab";
import {
  collabStore,
  findShareForPath,
  shareLocalPath,
  shareRelativePath,
} from "$lib/collab/collab.svelte";
import type { PluginCrdtApi, PluginCrdtMode, PluginCrdtSession, PluginSyncApi } from "./types";

function bytesToBase64(bytes: Uint8Array): string {
  let out = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    out += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(out);
}

function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

const syncChannelListeners = new Map<string, Set<(payload: unknown, senderId: string) => void>>();

export function createPluginSyncApi(pluginId: string): PluginSyncApi {
  return {
    getShareForPath(relPath: string) {
      return findShareForPath(relPath) ?? null;
    },
    getPeers(shareId: string) {
      const share = collabStore.shares.find((s) => s.id === shareId);
      if (!share) return [];
      const memberIds = new Set([share.ownerNodeId, ...share.peers.map((p) => p.nodeId)]);
      return collabStore.peerStatuses.filter((p) => memberIds.has(p.nodeId));
    },
    async broadcast(_shareId: string, channel: string, payload: unknown) {
      const key = `${pluginId}:${channel}`;
      const listeners = syncChannelListeners.get(key);
      if (!listeners) return;
      for (const fn of listeners) {
        try {
          fn(payload, collabStore.localNodeId);
        } catch {
          // Isolate plugin listener errors
        }
      }
    },
    onMessage(channel: string, handler: (payload: unknown, senderId: string) => void) {
      const key = `${pluginId}:${channel}`;
      let set = syncChannelListeners.get(key);
      if (!set) {
        set = new Set();
        syncChannelListeners.set(key, set);
      }
      set.add(handler);
      return () => {
        set?.delete(handler);
        if (set && set.size === 0) syncChannelListeners.delete(key);
      };
    },
  };
}

export function createPluginCrdtApi(): PluginCrdtApi {
  return {
    async openSession(opts: {
      vaultPath: string;
      relPath: string;
      seedContent?: string;
      mode: PluginCrdtMode;
      localNodeId: string;
      deviceName: string;
    }): Promise<PluginCrdtSession | null> {
      if (opts.mode === "none") return null;
      const share = findShareForPath(opts.relPath);
      if (!share) return null;
      const shareRel = shareRelativePath(share, opts.relPath);
      const ydoc = new Y.Doc();
      const awareness = new Awareness(ydoc);
      const realNodeId =
        opts.localNodeId && opts.localNodeId !== "local"
          ? opts.localNodeId
          : collabStore.localNodeId;
      const realName =
        (opts.deviceName && opts.deviceName !== "RiddleNote" ? opts.deviceName : "") ||
        collabStore.localNodeId?.slice(0, 6) ||
        "Me";
      awareness.setLocalStateField("user", {
        name: realName,
        nodeId: realNodeId,
      });

      const errorListeners = new Set<(err: unknown) => void>();
      const reconnectListeners = new Set<() => void>();
      const previewListeners = new Set<(clientId: number, patch: unknown | null) => void>();
      const emitError = (label: string, err: unknown) => {
        console.warn(`[rn:collab:${opts.relPath}] ${label}`, err);
        for (const fn of errorListeners) {
          try {
            fn(err);
          } catch {
            // Isolate listener error
          }
        }
      };

      const init = await collabOpenDoc(
        opts.vaultPath,
        share.id,
        shareRel,
        opts.seedContent ?? ""
      );
      if (init.updateB64) {
        try {
          Y.applyUpdate(ydoc, base64ToBytes(init.updateB64), "remote");
        } catch (err) {
          emitError("failed to apply initial Yjs snapshot", err);
        }
      }

      let stopped = false;
      const sendUpdate = (update: Uint8Array) => {
        if (stopped || update.byteLength === 0) return;
        void collabSendDocUpdate(
          opts.vaultPath,
          shareRel,
          share.id,
          bytesToBase64(update)
        ).catch((err) => emitError("failed to send DocUpdate", err));
      };

      // 1-slot latest-wins IPC gate: rapid pointer/preview updates overwrite
      // pending bytes instead of queuing stale frames across Tauri IPC.
      let awarenessInFlight = false;
      let pendingAwareness: Uint8Array | null = null;
      const pumpAwareness = () => {
        if (stopped || awarenessInFlight || !pendingAwareness) return;
        const next = pendingAwareness;
        pendingAwareness = null;
        awarenessInFlight = true;
        void collabSendAwareness(
          opts.vaultPath,
          shareRel,
          share.id,
          bytesToBase64(next)
        )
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

      const onDocUpdate = (update: Uint8Array, origin: unknown) => {
        if (origin !== "remote") sendUpdate(update);
      };
      ydoc.on("update", onDocUpdate);

      const onAwarenessUpdate = (
        { added, updated, removed }: { added: number[]; updated: number[]; removed: number[] },
        origin: unknown
      ) => {
        if (origin === "remote") {
          if (previewListeners.size > 0) {
            const changed = added.concat(updated, removed);
            const states = awareness.getStates();
            for (const cid of changed) {
              if (cid === ydoc.clientID) continue;
              const st = states.get(cid) as { preview?: unknown } | undefined;
              const patch = st?.preview ?? null;
              for (const fn of previewListeners) {
                try {
                  fn(cid, patch);
                } catch (err) {
                  emitError("preview listener threw", err);
                }
              }
            }
          }
          return;
        }
        const changed = added.concat(updated, removed);
        if (changed.length > 0) {
          sendAwareness(encodeAwarenessUpdate(awareness, changed));
        }
      };
      awareness.on("update", onAwarenessUpdate);

      const resyncSession = () => {
        if (stopped) return;
        try {
          sendUpdate(Y.encodeStateAsUpdate(ydoc));
          sendAwareness(encodeAwarenessUpdate(awareness, [ydoc.clientID]));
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

      const unlistenUpdate = await listen<{
        shareId: string;
        relPath: string;
        updateB64: string;
      }>("collab-doc-update", (ev) => {
        if (stopped || ev.payload.shareId !== share.id) return;
        if (
          ev.payload.relPath !== shareRel &&
          shareLocalPath(share, ev.payload.relPath) !== opts.relPath
        ) {
          return;
        }
        try {
          Y.applyUpdate(ydoc, base64ToBytes(ev.payload.updateB64), "remote");
        } catch (err) {
          emitError("failed to apply remote DocUpdate", err);
        }
      });

      const unlistenAwareness = await listen<{
        shareId: string;
        relPath: string;
        senderId?: string;
        updateB64: string;
      }>("collab-awareness", (ev) => {
        if (stopped || ev.payload.shareId !== share.id) return;
        if (
          ev.payload.relPath !== shareRel &&
          shareLocalPath(share, ev.payload.relPath) !== opts.relPath
        ) {
          return;
        }
        try {
          const beforeClients = new Set(awareness.getStates().keys());
          applyAwarenessUpdate(awareness, base64ToBytes(ev.payload.updateB64), "remote");
          // Evict stale clientIDs from the same device (nodeId) so reopening a
          // plugin file never accumulates ghost cursors or awareness timers.
          const states = awareness.getStates();
          const newestByNode = new Map<string, number>();
          for (const [cid, st] of states) {
            if (cid === ydoc.clientID) continue;
            const nid = (st as { user?: { nodeId?: string } })?.user?.nodeId;
            if (!nid) continue;
            if (!newestByNode.has(nid) || !beforeClients.has(cid)) {
              newestByNode.set(nid, cid);
            }
          }
          const staleIds: number[] = [];
          for (const [cid, st] of states) {
            if (cid === ydoc.clientID) continue;
            const nid = (st as { user?: { nodeId?: string } })?.user?.nodeId;
            if (nid && newestByNode.get(nid) !== cid) staleIds.push(cid);
          }
          if (staleIds.length > 0) {
            removeAwarenessStates(awareness, staleIds, "remote");
          }
        } catch (err) {
          emitError("failed to apply remote Awareness update", err);
        }
      });

      const unlistenPresence = await listen<{
        shareId: string;
        relPath: string;
      }>("collab-presence", (ev) => {
        if (stopped || ev.payload.shareId !== share.id || ev.payload.relPath !== shareRel) return;
        resyncSession();
      });

      const onOnline = () => resyncSession();
      const onVisibility = () => {
        if (typeof document !== "undefined" && !document.hidden) resyncSession();
      };
      if (typeof window !== "undefined") {
        window.addEventListener("online", onOnline);
        document.addEventListener("visibilitychange", onVisibility);
      }

      sendAwareness(encodeAwarenessUpdate(awareness, [ydoc.clientID]));

      return {
        shareId: share.id,
        shareRel,
        ydoc,
        awareness,
        mode: opts.mode,
        sendUpdate,
        sendAwareness,
        sendPreview(patch: unknown | null) {
          if (stopped) return;
          awareness.setLocalStateField("preview", patch);
        },
        onPreview(handler: (clientId: number, patch: unknown | null) => void) {
          previewListeners.add(handler);
          return () => previewListeners.delete(handler);
        },
        ackDiskSaved(content: string) {
          if (stopped) return;
          void collabAckDiskSaved(opts.vaultPath, share.id, shareRel, content).catch((err) =>
            emitError("failed to ack disk save", err)
          );
        },
        onError(handler: (err: unknown) => void) {
          errorListeners.add(handler);
          return () => errorListeners.delete(handler);
        },
        onReconnect(handler: () => void) {
          reconnectListeners.add(handler);
          return () => reconnectListeners.delete(handler);
        },
        stop() {
          stopped = true;
          pendingAwareness = null;
          if (typeof window !== "undefined") {
            window.removeEventListener("online", onOnline);
            document.removeEventListener("visibilitychange", onVisibility);
          }
          awareness.setLocalState(null);
          void collabSendAwareness(
            opts.vaultPath,
            shareRel,
            share.id,
            bytesToBase64(encodeAwarenessUpdate(awareness, [ydoc.clientID]))
          ).catch(() => {});
          ydoc.off("update", onDocUpdate);
          awareness.off("update", onAwarenessUpdate);
          unlistenUpdate();
          unlistenAwareness();
          unlistenPresence();
          errorListeners.clear();
          reconnectListeners.clear();
          previewListeners.clear();
          awareness.destroy();
          ydoc.destroy();
        },
      };
    },
  };
}
