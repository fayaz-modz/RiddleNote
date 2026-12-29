import * as Y from "yjs";
import { yCollab } from "y-codemirror.next";
import type { Compartment } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import {
  setRemoteDocCaretsEffect,
  type RemoteDocCaret,
} from "$lib/editor/tableWidget";
import type { ShareEntry } from "$lib/types";
import { createShareLiveSession } from "./sessionCore";

export interface CollabColor {
  color: string;
  light: string;
}

export interface LiveSessionParams {
  view: EditorView;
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
  onActiveChange: (active: boolean) => void;
  onApplyExternalBody: (fn: ((nextBody: string) => void) | null) => void;
  isDirty?: () => boolean;
  refreshCleanFromDisk?: () => Promise<string | null>;
  applyCleanDiskText?: (view: EditorView, nextText: string) => void;
  untrack: <T>(fn: () => T) => T;
}

export function startLiveCollabSession(p: LiveSessionParams): () => void {
  const {
    view,
    compartment,
    shareId,
    shareRel,
    vaultPath,
    relPath,
    shareSnapshot,
    localNodeId,
    deviceName,
    colorForId,
    computeMinimalDiff,
    onActiveChange,
    onApplyExternalBody,
    untrack,
  } = p;

  const shortId = untrack(() => localNodeId.slice(0, 6) || "Me");
  const myColor = untrack(() => colorForId(localNodeId || shortId));
  const session = createShareLiveSession({
    vaultPath,
    relPath,
    shareId,
    shareRel,
    shareSnapshot,
    user: {
      name: untrack(() => deviceName) || shortId,
      color: myColor.color,
      colorLight: myColor.light,
      nodeId: untrack(() => localNodeId),
    },
    docCoalesceMs: 60,
  });

  const { ydoc, awareness } = session;
  const ytext = ydoc.getText("content");
  let remoteCaretQueued = false;

  const flushRemoteCarets = () => {
    remoteCaretQueued = false;
    if (session.isStopped()) return;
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
          const anchorAbs = Y.createAbsolutePositionFromRelativePosition(anchorRel, ydoc);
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
    if (session.isStopped() || remoteCaretQueued) return;
    remoteCaretQueued = true;
    queueMicrotask(flushRemoteCarets);
  };

  ydoc.on("update", syncRemoteCarets);
  awareness.on("update", syncRemoteCarets);

  void (async () => {
    let beforeDoc = view.state.doc.toString();
    if (p.refreshCleanFromDisk) {
      const fresh = await p.refreshCleanFromDisk();
      if (session.isStopped() || p.currentView() !== view) return;
      if (fresh !== null && view.state.doc.toString() === beforeDoc && fresh !== beforeDoc) {
        if (p.applyCleanDiskText) {
          p.applyCleanDiskText(view, fresh);
        } else {
          const sel = view.state.selection.main;
          view.dispatch({
            changes: { from: 0, to: view.state.doc.length, insert: fresh },
            selection: {
              anchor: Math.min(sel.anchor, fresh.length),
              head: Math.min(sel.head, fresh.length),
            },
          });
        }
        beforeDoc = fresh;
      }
    }
    const seedIsDirty = p.isDirty ? p.isDirty() : false;
    const ok = await session.start(beforeDoc.replace(/\r\n/g, "\n"), seedIsDirty);
    if (!ok || session.isStopped() || p.currentView() !== view) return;

    const currentDoc = view.state.doc.toString();
    let yRaw = ytext.toString();
    if (currentDoc !== beforeDoc) {
      // User typed while openDoc was in flight: merge local delta onto Y.Text.
      const diff = computeMinimalDiff(beforeDoc, currentDoc);
      ydoc.transact(() => {
        if (diff.to > diff.from) ytext.delete(diff.from, diff.to - diff.from);
        if (diff.insert.length > 0) ytext.insert(diff.from, diff.insert);
      }, "local-init");
      yRaw = ytext.toString();
    }
    if (currentDoc !== yRaw) {
      const sel = view.state.selection.main;
      const maxPos = yRaw.length;
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: yRaw },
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
    onActiveChange(true);
    session.broadcastAwareness();
  })();

  return () => {
    onActiveChange(false);
    onApplyExternalBody(null);
    p.currentView()?.dispatch({ effects: setRemoteDocCaretsEffect.of([]) });
    ydoc.off("update", syncRemoteCarets);
    awareness.off("update", syncRemoteCarets);
    session.stop();
    if (p.currentView() === view) {
      view.dispatch({ effects: compartment.reconfigure([]) });
    }
  };
}
