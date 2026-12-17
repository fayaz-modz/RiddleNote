import { listen } from "@tauri-apps/api/event";
import * as Y from "yjs";
import { yCollab } from "y-codemirror.next";
import {
  Awareness,
  applyAwarenessUpdate,
  encodeAwarenessUpdate,
  removeAwarenessStates,
} from "y-protocols/awareness";
import type { Compartment } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import {
  setRemoteDocCaretsEffect,
  type RemoteDocCaret,
} from "$lib/editor/tableWidget";
import {
  collabOpenDoc,
  collabSendAwareness,
  collabSendDocUpdate,
} from "$lib/api/collab";
import { shareLocalPath, upsertPresence } from "$lib/collab/collab.svelte";
import type { ShareEntry } from "$lib/types";

/**
 * One live collaboration session: owns the Yjs doc + awareness for a single
 * open note in a Share, seeds/merges the editor content with the Rust relay,
 * broadcasts local updates, and applies remote updates/awareness delivered
 * by Tauri events. The caller (NoteEditor) supplies the CodeMirror view and
 * the compartment the `yCollab` extension is reconfigured into; its
 * interface is `start()` returning a `stop()` that fully tears the session
 * down (including clearing the compartment).
 *
 * Lifecycle preserved verbatim from its original inline effect:
 * - events are filtered by share id and either the exact share-relative
 *   path or a receiver-side local path match via `shareLocalPath`;
 * - updates and awareness are coalesced over 60 ms;
 * - typing while `collabOpenDoc` is in flight is merged onto Y.Text rather
 *   than discarded;
 * - `collab-presence` for this file pushes the full doc state + cursor;
 * - a failed init silently falls back to local editing.
 */

export interface CollabColor {
  color: string;
  light: string;
}

export interface LiveSessionParams {
  view: EditorView;
  /** Returns the editor's *current* view (may change if the editor remounts). */
  currentView: () => EditorView | null;
  compartment: Compartment;
  shareId: string;
  shareRel: string;
  vaultPath: string;
  relPath: string;
  shareSnapshot: ShareEntry | null;
  localNodeId: string;
  deviceName: string;
  colorForId: (id: string) => CollabColor;
  computeMinimalDiff: (prev: string, next: string) => { from: number; to: number; insert: string };
  bytesToBase64: (bytes: Uint8Array) => string;
  base64ToBytes: (b64: string) => Uint8Array;
  /** Notification hooks the editor uses to know the session is live. */
  onActiveChange: (active: boolean) => void;
  onApplyExternalBody: (fn: ((nextBody: string) => void) | null) => void;
  /** Reactive getters, read untracked at session start. */
  untrack: <T>(fn: () => T) => T;
}

export function startLiveCollabSession(p: LiveSessionParams): () => void {
  const { view, compartment, shareId, shareRel, vaultPath: vp, relPath: rp, shareSnapshot } = p;
  const {
    localNodeId,
    deviceName,
    colorForId,
    computeMinimalDiff,
    bytesToBase64,
    base64ToBytes,
    onActiveChange,
    onApplyExternalBody,
    untrack,
  } = p;

  let cancelled = false;
  let yCollabAttached = false;
  const ydoc = new Y.Doc();
  const ytext = ydoc.getText("content");
  const awareness = new Awareness(ydoc);
  const shortId = untrack(() => localNodeId.slice(0, 6) || "Me");
  const myColor = untrack(() => colorForId(localNodeId || shortId));
  awareness.setLocalStateField("user", {
    name: untrack(() => deviceName) || shortId,
    color: myColor.color,
    colorLight: myColor.light,
    nodeId: untrack(() => localNodeId),
  });

  let unlistenUpdate: (() => void) | null = null;
  let unlistenAwareness: (() => void) | null = null;
  let unlistenPresence: (() => void) | null = null;
  let pendingYUpdates: Uint8Array[] = [];
  let yUpdateTimer: ReturnType<typeof setTimeout> | null = null;
  let pendingAwarenessIds = new Set<number>();
  let awarenessTimer: ReturnType<typeof setTimeout> | null = null;

  const flushYUpdates = () => {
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
    void collabSendDocUpdate(vp, shareRel, shareId, bytesToBase64(merged));
  };

  const flushAwareness = () => {
    if (awarenessTimer) {
      clearTimeout(awarenessTimer);
      awarenessTimer = null;
    }
    if (cancelled || pendingAwarenessIds.size === 0) {
      pendingAwarenessIds.clear();
      return;
    }
    const ids = Array.from(pendingAwarenessIds);
    pendingAwarenessIds.clear();
    const encoded = encodeAwarenessUpdate(awareness, ids);
    void collabSendAwareness(vp, shareRel, shareId, bytesToBase64(encoded));
  };

  const broadcastCurrentAwareness = () => {
    if (cancelled) return;
    const encoded = encodeAwarenessUpdate(awareness, [ydoc.clientID]);
    void collabSendAwareness(vp, shareRel, shareId, bytesToBase64(encoded));
  };

  const onYUpdate = (update: Uint8Array, origin: unknown) => {
    if (origin === "remote" || cancelled) return;
    pendingYUpdates.push(update);
    if (!yUpdateTimer) {
      yUpdateTimer = setTimeout(flushYUpdates, 60);
    }
  };
  const onAwarenessUpdate = (
    changes: { added: number[]; updated: number[]; removed: number[] },
    origin: unknown
  ) => {
    if (origin === "remote" || cancelled) return;
    for (const id of changes.added) pendingAwarenessIds.add(id);
    for (const id of changes.updated) pendingAwarenessIds.add(id);
    for (const id of changes.removed) pendingAwarenessIds.add(id);
    if (pendingAwarenessIds.size === 0) return;
    if (!awarenessTimer) {
      awarenessTimer = setTimeout(flushAwareness, 60);
    }
  };

  let remoteCaretQueued = false;
  const flushRemoteCarets = () => {
    remoteCaretQueued = false;
    if (cancelled) return;
    const activeView = p.currentView();
    if (!activeView) return;
    const carets: RemoteDocCaret[] = [];
    for (const [cid, st] of awareness.getStates()) {
      if (cid === ydoc.clientID) continue;
      const state = st as {
        user?: { name?: string; color?: string; colorLight?: string };
        cursor?: { anchor?: unknown; head?: unknown };
      } | null;
      if (!state?.cursor?.head) continue;
      try {
        const headRel = Y.createRelativePositionFromJSON(state.cursor.head);
        const headAbs = Y.createAbsolutePositionFromRelativePosition(headRel, ydoc);
        if (!headAbs || headAbs.type !== ytext) continue;
        let anchorIndex = headAbs.index;
        if (state.cursor.anchor) {
          const anchorRel = Y.createRelativePositionFromJSON(state.cursor.anchor);
          const anchorAbs = Y.createAbsolutePositionFromRelativePosition(
            anchorRel,
            ydoc
          );
          if (anchorAbs && anchorAbs.type === ytext) {
            anchorIndex = anchorAbs.index;
          }
        }
        carets.push({
          clientId: cid,
          name: state.user?.name ?? "",
          color: state.user?.color ?? "#3b82f6",
          colorLight: state.user?.colorLight,
          head: headAbs.index,
          anchor: anchorIndex,
        });
      } catch {
        // ignore invalid relative position
      }
    }
    activeView.dispatch({ effects: setRemoteDocCaretsEffect.of(carets) });
  };
  const syncRemoteCarets = () => {
    if (cancelled || remoteCaretQueued) return;
    remoteCaretQueued = true;
    queueMicrotask(flushRemoteCarets);
  };

  ydoc.on("update", onYUpdate);
  ydoc.on("update", () => {
    if (!cancelled) syncRemoteCarets();
  });
  awareness.on("update", onAwarenessUpdate);
  awareness.on("update", () => {
    if (!cancelled) syncRemoteCarets();
  });

  void (async () => {
    try {
      const beforeDoc = view.state.doc.toString();
      const init = await collabOpenDoc(
        vp,
        shareId,
        shareRel,
        beforeDoc.replace(/\r\n/g, "\n")
      );
      if (cancelled || p.currentView() !== view) return;
      Y.applyUpdate(ydoc, base64ToBytes(init.updateB64), "remote");

      const currentDoc = view.state.doc.toString();
      let yRaw = ytext.toString();
      if (currentDoc !== beforeDoc) {
        // User typed while collabOpenDoc was waiting: merge local delta onto Y.Text instead of discarding keystrokes.
        const diff = computeMinimalDiff(beforeDoc, currentDoc);
        ydoc.transact(() => {
          if (diff.to > diff.from) ytext.delete(diff.from, diff.to - diff.from);
          if (diff.insert.length > 0) ytext.insert(diff.from, diff.insert);
        }, "local-init");
        yRaw = ytext.toString();
      }
      const yStr = yRaw;
      if (currentDoc !== yStr) {
        const sel = view.state.selection.main;
        const maxPos = yStr.length;
        view.dispatch({
          changes: { from: 0, to: view.state.doc.length, insert: yStr },
          selection: {
            anchor: Math.min(sel.anchor, maxPos),
            head: Math.min(sel.head, maxPos),
          },
        });
      }

      view.dispatch({
        effects: compartment.reconfigure([
          yCollab(ytext, awareness, { undoManager: false }),
          EditorView.updateListener.of((vu) => {
            if (!vu.selectionSet && !vu.docChanged && !vu.focusChanged) return;
            const localState = awareness.getLocalState() as {
              cursor?: { anchor?: unknown; head?: unknown } | null;
            } | null;
            if (!localState) return;
            const docHasFocus = vu.view.dom.ownerDocument.hasFocus();
            const widgetFocused =
              !vu.view.hasFocus &&
              docHasFocus &&
              vu.view.dom.contains(document.activeElement);
            if (!widgetFocused) return;
            const sel = vu.state.selection.main;
            const anchor = Y.createRelativePositionFromTypeIndex(ytext, sel.anchor);
            const head = Y.createRelativePositionFromTypeIndex(ytext, sel.head);
            const curAnchor = localState.cursor?.anchor
              ? Y.createRelativePositionFromJSON(localState.cursor.anchor)
              : null;
            const curHead = localState.cursor?.head
              ? Y.createRelativePositionFromJSON(localState.cursor.head)
              : null;
            if (
              !localState.cursor ||
              !curAnchor ||
              !curHead ||
              !Y.compareRelativePositions(curAnchor, anchor) ||
              !Y.compareRelativePositions(curHead, head)
            ) {
              awareness.setLocalStateField("cursor", { anchor, head });
            }
          }),
        ]),
      });
      onApplyExternalBody((nextBody: string) => {
        const curY = ytext.toString();
        if (curY === nextBody) return;
        const diff = computeMinimalDiff(curY, nextBody);
        ydoc.transact(() => {
          if (diff.to > diff.from) ytext.delete(diff.from, diff.to - diff.from);
          if (diff.insert.length > 0) ytext.insert(diff.from, diff.insert);
        }, "external-reload");
      });
      yCollabAttached = true;
      onActiveChange(true);
      broadcastCurrentAwareness();

      unlistenUpdate = await listen<{
        shareId: string;
        relPath: string;
        updateB64: string;
      }>("collab-doc-update", (ev) => {
        if (cancelled || ev.payload.shareId !== shareId) return;
        if (
          ev.payload.relPath !== shareRel &&
          (!shareSnapshot || shareLocalPath(shareSnapshot, ev.payload.relPath) !== rp)
        ) {
          return;
        }
        Y.applyUpdate(ydoc, base64ToBytes(ev.payload.updateB64), "remote");
      });

      unlistenAwareness = await listen<{
        shareId: string;
        relPath: string;
        senderId?: string;
        updateB64: string;
      }>("collab-awareness", (ev) => {
        if (cancelled || ev.payload.shareId !== shareId) return;
        if (
          ev.payload.relPath !== shareRel &&
          (!shareSnapshot || shareLocalPath(shareSnapshot, ev.payload.relPath) !== rp)
        ) {
          return;
        }
        const beforeClients = new Set(awareness.getStates().keys());
        applyAwarenessUpdate(
          awareness,
          base64ToBytes(ev.payload.updateB64),
          "remote"
        );
        // Evict any older clientID belonging to the same device (`user.nodeId`),
        // preventing duplicate stale cursors when a peer closes & reopens a note.
        const states = awareness.getStates();
        const newestByNode = new Map<string, number>();
        for (const [cid, st] of states) {
          if (cid === ydoc.clientID) continue;
          const nid = (st as { user?: { nodeId?: string } })?.user?.nodeId;
          if (!nid) continue;
          const prev = newestByNode.get(nid);
          if (prev === undefined || !beforeClients.has(cid)) {
            newestByNode.set(nid, cid);
          }
        }
        const staleIds: number[] = [];
        for (const [cid, st] of states) {
          if (cid === ydoc.clientID) continue;
          const nid = (st as { user?: { nodeId?: string } })?.user?.nodeId;
          if (nid && newestByNode.get(nid) !== cid) {
            staleIds.push(cid);
          }
        }
        if (staleIds.length > 0) {
          removeAwarenessStates(awareness, staleIds, "remote");
        }
        if (ev.payload.senderId) {
          let activeName = "";
          let hasActive = false;
          for (const [cid, st] of awareness.getStates()) {
            if (cid === ydoc.clientID) continue;
            const user = (st as { user?: { nodeId?: string; name?: string } })?.user;
            if (user?.nodeId === ev.payload.senderId) {
              hasActive = true;
              activeName = user.name || "";
              break;
            }
          }
          upsertPresence({
            shareId,
            relPath: hasActive ? shareRel : "",
            senderId: ev.payload.senderId,
            senderName: activeName,
          });
        }
      });

      // Whenever another peer opens this same file, share our full Yjs state + cursor right away.
      unlistenPresence = await listen<{
        shareId: string;
        relPath: string;
      }>("collab-presence", (ev) => {
        if (cancelled || ev.payload.shareId !== shareId) return;
        if (ev.payload.relPath !== shareRel) return;
        const fullState = Y.encodeStateAsUpdate(ydoc);
        void collabSendDocUpdate(vp, shareRel, shareId, bytesToBase64(fullState));
        broadcastCurrentAwareness();
      });
    } catch {
      // Fallback to local editing if iroh collab doc init fails.
    }
  })();

  return () => {
    cancelled = true;
    onActiveChange(false);
    onApplyExternalBody(null);
    p.currentView()?.dispatch({ effects: setRemoteDocCaretsEffect.of([]) });
    flushYUpdates();
    if (awarenessTimer) {
      clearTimeout(awarenessTimer);
      awarenessTimer = null;
    }
    if (yCollabAttached) {
      awareness.setLocalState(null);
      const removeBytes = encodeAwarenessUpdate(awareness, [ydoc.clientID]);
      void collabSendAwareness(vp, shareRel, shareId, bytesToBase64(removeBytes));
    }
    ydoc.off("update", onYUpdate);
    awareness.off("update", onAwarenessUpdate);
    unlistenUpdate?.();
    unlistenAwareness?.();
    unlistenPresence?.();
    awareness.destroy();
    ydoc.destroy();
    if (p.currentView() === view) {
      view.dispatch({ effects: compartment.reconfigure([]) });
    }
  };
}
