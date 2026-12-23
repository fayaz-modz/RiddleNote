import {
  collabStore,
  findShareForPath,
  getPeerDisplayName,
  shareRelativePath,
} from "$lib/collab/collab.svelte";
import { createShareLiveSession } from "$lib/collab/sessionCore";
import type { PluginCrdtApi, PluginCrdtMode, PluginCrdtSession, PluginSyncApi } from "./types";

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
      return collabStore.peerStatuses
        .filter((p) => memberIds.has(p.nodeId))
        .map((p) => ({ ...p, name: getPeerDisplayName(p.nodeId, p.name) }));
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
      const realNodeId =
        opts.localNodeId && opts.localNodeId !== "local"
          ? opts.localNodeId
          : collabStore.localNodeId;
      const realName =
        (opts.deviceName && opts.deviceName !== "RiddleNote" ? opts.deviceName : "") ||
        collabStore.localDeviceName ||
        collabStore.localNodeId?.slice(0, 6) ||
        "Me";

      const session = createShareLiveSession({
        vaultPath: opts.vaultPath,
        relPath: opts.relPath,
        shareId: share.id,
        shareRel,
        shareSnapshot: share,
        user: { name: realName, nodeId: realNodeId },
        docCoalesceMs: 0,
      });

      const ok = await session.start(opts.seedContent ?? "");
      if (!ok) {
        session.stop();
        return null;
      }

      return {
        shareId: session.shareId,
        shareRel: session.shareRel,
        ydoc: session.ydoc,
        awareness: session.awareness,
        mode: opts.mode,
        sendUpdate: session.sendUpdate,
        sendAwareness: session.sendAwareness,
        sendPreview: session.sendPreview,
        onPreview: session.onPreview,
        ackDiskSaved: session.ackDiskSaved,
        onError: session.onError,
        onReconnect: session.onReconnect,
        stop: session.stop,
      };
    },
  };
}
