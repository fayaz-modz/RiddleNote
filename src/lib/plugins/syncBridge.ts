import { listen } from "@tauri-apps/api/event";
import * as Y from "yjs";
import {
  Awareness,
  applyAwarenessUpdate,
  encodeAwarenessUpdate,
  removeAwarenessStates,
} from "y-protocols/awareness";
import {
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

      const init = await collabOpenDoc(
        opts.vaultPath,
        share.id,
        shareRel,
        opts.seedContent ?? ""
      );
      if (init.updateB64) {
        Y.applyUpdate(ydoc, base64ToBytes(init.updateB64), "remote");
      }

      const sendUpdate = (update: Uint8Array) => {
        void collabSendDocUpdate(
          opts.vaultPath,
          shareRel,
          share.id,
          bytesToBase64(update)
        );
      };
      const sendAwareness = (update: Uint8Array) => {
        void collabSendAwareness(
          opts.vaultPath,
          shareRel,
          share.id,
          bytesToBase64(update)
        );
      };

      const onDocUpdate = (update: Uint8Array, origin: unknown) => {
        if (origin !== "remote") sendUpdate(update);
      };
      ydoc.on("update", onDocUpdate);

      const onAwarenessUpdate = (
        { added, updated, removed }: { added: number[]; updated: number[]; removed: number[] },
        origin: unknown
      ) => {
        if (origin === "remote") return;
        const changed = added.concat(updated, removed);
        if (changed.length > 0) {
          sendAwareness(encodeAwarenessUpdate(awareness, changed));
        }
      };
      awareness.on("update", onAwarenessUpdate);

      const unlistenUpdate = await listen<{
        shareId: string;
        relPath: string;
        updateB64: string;
      }>("collab-doc-update", (ev) => {
        if (ev.payload.shareId !== share.id) return;
        if (
          ev.payload.relPath !== shareRel &&
          shareLocalPath(share, ev.payload.relPath) !== opts.relPath
        ) {
          return;
        }
        Y.applyUpdate(ydoc, base64ToBytes(ev.payload.updateB64), "remote");
      });

      const unlistenAwareness = await listen<{
        shareId: string;
        relPath: string;
        senderId?: string;
        updateB64: string;
      }>("collab-awareness", (ev) => {
        if (ev.payload.shareId !== share.id) return;
        if (
          ev.payload.relPath !== shareRel &&
          shareLocalPath(share, ev.payload.relPath) !== opts.relPath
        ) {
          return;
        }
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
      });

      const unlistenPresence = await listen<{
        shareId: string;
        relPath: string;
      }>("collab-presence", (ev) => {
        if (ev.payload.shareId !== share.id || ev.payload.relPath !== shareRel) return;
        sendUpdate(Y.encodeStateAsUpdate(ydoc));
        sendAwareness(encodeAwarenessUpdate(awareness, [ydoc.clientID]));
      });

      sendAwareness(encodeAwarenessUpdate(awareness, [ydoc.clientID]));

      return {
        shareId: share.id,
        shareRel,
        ydoc,
        awareness,
        mode: opts.mode,
        sendUpdate,
        sendAwareness,
        stop() {
          awareness.setLocalState(null);
          sendAwareness(encodeAwarenessUpdate(awareness, [ydoc.clientID]));
          ydoc.off("update", onDocUpdate);
          awareness.off("update", onAwarenessUpdate);
          unlistenUpdate();
          unlistenAwareness();
          unlistenPresence();
          awareness.destroy();
          ydoc.destroy();
        },
      };
    },
  };
}
