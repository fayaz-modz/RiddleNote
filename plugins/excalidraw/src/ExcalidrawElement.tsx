import { useEffect, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import React from "react";
import {
  CaptureUpdateAction,
  Excalidraw,
  PointerBatcher,
  ToldSelection,
  reconcileElements,
  throttleCollabUpdate,
} from "@excalidraw/excalidraw";
import "@excalidraw/excalidraw/index.css";
import "./overrides.css";
import {
  parseScene,
  serializeScene,
  type ExcalidrawElementLike,
} from "./sync";
import {
  DEFAULT_SETTINGS,
  readSettings,
  type EditorHostContext,
  type ExcalidrawSettings,
} from "./types";

interface ExcalidrawApiLike {
  updateScene: (opts: {
    elements?: ExcalidrawElementLike[];
    collaborators?: Map<string, Record<string, unknown>>;
    captureUpdate?: unknown;
  }) => void;
  updateCollaboratorPointer?: (socketId: string, payload: unknown) => void;
  getSceneElementsIncludingDeleted?: () => readonly ExcalidrawElementLike[];
  getAppState?: () => Record<string, unknown>;
}

const CURSOR_PALETTE = [
  { background: "#2563eb", stroke: "#1d4ed8" },
  { background: "#db2777", stroke: "#be185d" },
  { background: "#059669", stroke: "#047857" },
  { background: "#d97706", stroke: "#b45309" },
  { background: "#7c3aed", stroke: "#6d28d9" },
  { background: "#0891b2", stroke: "#0e7490" },
];

function colorForClient(id: number) {
  return CURSOR_PALETTE[Math.abs(id) % CURSOR_PALETTE.length];
}

function elemKey(el: ExcalidrawElementLike): string {
  const v = typeof el.version === "number" ? el.version : 0;
  const n = typeof el.versionNonce === "number" ? el.versionNonce : 0;
  return `${v}:${n}`;
}

function sortByIndex(elements: ExcalidrawElementLike[]): ExcalidrawElementLike[] {
  return [...elements].sort((a, b) => {
    const ia = typeof a.index === "string" ? a.index : "";
    const ib = typeof b.index === "string" ? b.index : "";
    if (ia < ib) return -1;
    if (ia > ib) return 1;
    return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
  });
}

function ExcalidrawEditorView({
  ctx,
  theme,
}: {
  ctx: EditorHostContext;
  theme: "light" | "dark";
}) {
  const apiRef = useRef<ExcalidrawApiLike | null>(null);
  const ydocRef = useRef<{ transact?: (fn: () => void) => void } | null>(null);
  const awarenessRef = useRef<{
    setLocalStateField: (field: string, value: unknown) => void;
    getStates: () => Map<number, Record<string, unknown>>;
    on: (ev: string, fn: () => void) => void;
    off: (ev: string, fn: () => void) => void;
  } | null>(null);
  const elMapRef = useRef<{
    get: (k: string) => unknown;
    set: (k: string, v: unknown) => void;
    values: () => IterableIterator<unknown>;
    observe: (fn: () => void) => void;
    unobserve: (fn: () => void) => void;
  } | null>(null);
  const batcherRef = useRef<PointerBatcher | null>(null);
  const toldSelectionRef = useRef(new ToldSelection());
  const throttledPublishRef = useRef<(() => void) & { cancel?: () => void } | null>(null);
  const lastVersionsRef = useRef<Map<string, string>>(new Map());
  const lastCollabKeyRef = useRef("");
  const pointerDownRef = useRef(false);
  const preTouchIdsRef = useRef<Set<string> | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const diskTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const applyingRemoteRef = useRef(false);
  const lastSerializedRef = useRef(ctx.content);
  const pendingSceneRef = useRef<{
    elements: readonly ExcalidrawElementLike[];
    appState: Record<string, unknown>;
    files: Record<string, unknown>;
  } | null>(null);
  const settingsRef = useRef<ExcalidrawSettings>(DEFAULT_SETTINGS);
  const [settings, setSettings] = useState<ExcalidrawSettings>(DEFAULT_SETTINGS);
  const initialScene = useRef(parseScene(ctx.content));

  useEffect(() => {
    settingsRef.current = settings;
  }, [settings]);

  useEffect(() => {
    let active = true;
    void ctx.plugin.settings.load().then((raw) => {
      if (active) setSettings(readSettings(raw));
    });
    return () => {
      active = false;
    };
  }, [ctx.plugin.settings]);

  const publishPendingElements = () => {
    const pending = pendingSceneRef.current;
    const elMap = elMapRef.current;
    if (!pending || !elMap) return;

    const changedEls: Array<{ el: ExcalidrawElementLike; verKey: string }> = [];
    for (const el of pending.elements) {
      if (!el?.id) continue;
      const lv = typeof el.version === "number" ? el.version : 0;
      const ln = typeof el.versionNonce === "number" ? el.versionNonce : 0;
      const verKey = `${lv}:${ln}`;
      if (lastVersionsRef.current.get(el.id) !== verKey) {
        const remote = elMap.get(el.id) as ExcalidrawElementLike | undefined;
        const rv = remote && typeof remote.version === "number" ? remote.version : -1;
        const rn = remote && typeof remote.versionNonce === "number" ? remote.versionNonce : -1;
        if (!remote || lv > rv || (lv === rv && ln !== rn)) {
          changedEls.push({ el: { ...el }, verKey });
        }
      }
    }
    if (changedEls.length === 0) return;

    // Flush pointer batch with the scene update so remote cursor stays locked
    // to the shape being moved or resized (official Excalidraw @next contract).
    batcherRef.current?.flush();

    const writeBatch = () => {
      for (const { el, verKey } of changedEls) {
        lastVersionsRef.current.set(el.id, verKey);
        elMap.set(el.id, el);
      }
    };
    if (ydocRef.current?.transact) {
      ydocRef.current.transact(writeBatch);
    } else {
      writeBatch();
    }
  };

  useEffect(() => {
    const publish = throttleCollabUpdate(() => {
      publishPendingElements();
    });
    throttledPublishRef.current = publish as (() => void) & { cancel?: () => void };

    const batcher = new PointerBatcher((batch) => {
      awarenessRef.current?.setLocalStateField("pointerBatch", batch);
    });
    batcherRef.current = batcher;

    const onVisibility = () => {
      if (document.hidden) batcher.stop();
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      batcher.reset();
      batcherRef.current = null;
      throttledPublishRef.current?.cancel?.();
      throttledPublishRef.current = null;
    };
  }, []);

  useEffect(() => {
    let stopped = false;
    let sessionStop: (() => void) | null = null;
    const share = ctx.plugin.sync.getShareForPath(ctx.relPath);
    if (!share) return;

    void (async () => {
      const session = await ctx.plugin.crdt.openSession({
        vaultPath: ctx.vaultPath,
        relPath: ctx.relPath,
        seedContent: ctx.content,
        mode: "json",
        localNodeId: "local",
        deviceName: "RiddleNote",
      });
      if (!session || stopped) {
        session?.stop();
        return;
      }

      const elMap = session.ydoc.getMap("excalidraw-elements");
      ydocRef.current = session.ydoc as unknown as { transact?: (fn: () => void) => void };
      elMapRef.current = elMap;
      awarenessRef.current = session.awareness;
      toldSelectionRef.current.reset();
      const localClientId = (session.ydoc as unknown as { clientID?: number }).clientID;

      const syncCollaborators = () => {
        if (stopped || !apiRef.current) return;
        const states = session.awareness.getStates();
        const collaborators = new Map<string, Record<string, unknown>>();
        const keyParts: string[] = [];
        for (const [cid, state] of states.entries()) {
          if (cid === localClientId) continue;
          const user = (state?.user ?? {}) as { name?: string; nodeId?: string };
          const selectedElementIds = (state?.selection ?? undefined) as
            | Record<string, true>
            | undefined;
          const username = user.name || user.nodeId?.slice(0, 6) || `Peer ${cid}`;
          const color = colorForClient(cid);
          collaborators.set(String(cid), {
            id: String(cid),
            username,
            color,
            selectedElementIds,
          });
          keyParts.push(`${cid}:${username}:${JSON.stringify(selectedElementIds ?? {})}`);
        }
        const nextCollabKey = keyParts.sort().join("|");
        if (nextCollabKey !== lastCollabKeyRef.current) {
          lastCollabKeyRef.current = nextCollabKey;
          apiRef.current.updateScene({
            collaborators,
            captureUpdate: CaptureUpdateAction.NEVER,
          });
        }

        for (const [cid, state] of states.entries()) {
          if (cid === localClientId) continue;
          if (state?.pointerBatch && apiRef.current.updateCollaboratorPointer) {
            apiRef.current.updateCollaboratorPointer(String(cid), state.pointerBatch);
          }
        }
      };
      session.awareness.on("change", syncCollaborators);

      const applyFromMap = () => {
        if (stopped || !apiRef.current) return;
        const remoteEls: ExcalidrawElementLike[] = [];
        for (const val of elMap.values()) {
          if (val && typeof val === "object" && "id" in val) {
            remoteEls.push(val as ExcalidrawElementLike);
          }
        }
        if (remoteEls.length === 0) return;

        // Sort by fractional `index` so reconcileElements preserves z-order
        // and doesn't misread reordered items as moved.
        const sortedRemote = sortByIndex(remoteEls);
        const localEls = apiRef.current.getSceneElementsIncludingDeleted?.() ?? [];
        const localAppState = apiRef.current.getAppState?.() ?? {};
        const merged = reconcileElements(
          localEls as never,
          sortedRemote as never,
          localAppState as never
        ) as unknown as ExcalidrawElementLike[];

        let changed = false;
        for (const el of merged) {
          if (!el?.id) continue;
          const k = elemKey(el);
          if (lastVersionsRef.current.get(el.id) !== k) {
            lastVersionsRef.current.set(el.id, k);
            changed = true;
          }
        }
        if (!changed) return;

        applyingRemoteRef.current = true;
        apiRef.current.updateScene({
          elements: merged,
          captureUpdate: CaptureUpdateAction.NEVER,
        });
        applyingRemoteRef.current = false;
      };

      const onMapChange = () => applyFromMap();
      elMap.observe(onMapChange);

      const seedBatch = () => {
        for (const el of initialScene.current.elements) {
          if (!el?.id) continue;
          const existing = elMap.get(el.id) as ExcalidrawElementLike | undefined;
          const lv = typeof el.version === "number" ? el.version : 0;
          const rv = existing && typeof existing.version === "number" ? existing.version : -1;
          if (!existing || lv > rv) {
            elMap.set(el.id, { ...el });
            lastVersionsRef.current.set(el.id, elemKey(el));
          }
        }
      };
      if (ydocRef.current?.transact) {
        ydocRef.current.transact(seedBatch);
      } else {
        seedBatch();
      }
      applyFromMap();
      syncCollaborators();

      sessionStop = () => {
        session.awareness.off("change", syncCollaborators);
        awarenessRef.current = null;
        ydocRef.current = null;
        elMap.unobserve(onMapChange);
        elMapRef.current = null;
        session.stop();
      };
    })();

    return () => {
      stopped = true;
      sessionStop?.();
    };
  }, [ctx.vaultPath, ctx.relPath]);

  useEffect(() => {
    return () => {
      if (diskTimerRef.current) clearTimeout(diskTimerRef.current);
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      publishPendingElements();
      const pending = pendingSceneRef.current;
      if (pending) {
        const flushed = serializeScene({
          type: "excalidraw",
          version: 2,
          source: "riddlenote-excalidraw",
          elements: [...pending.elements],
          appState: pending.appState,
          files: pending.files,
        });
        if (flushed !== lastSerializedRef.current) {
          lastSerializedRef.current = flushed;
          ctx.onChange(flushed);
          ctx.onSave();
        }
      }
    };
  }, []);

  const scheduleDiskFlush = (delayMs: number) => {
    if (diskTimerRef.current) clearTimeout(diskTimerRef.current);
    diskTimerRef.current = setTimeout(() => {
      if (pointerDownRef.current) {
        scheduleDiskFlush(300);
        return;
      }
      const pending = pendingSceneRef.current;
      if (!pending) return;
      const nextSerialized = serializeScene({
        type: "excalidraw",
        version: 2,
        source: "riddlenote-excalidraw",
        elements: [...pending.elements],
        appState: pending.appState,
        files: pending.files,
      });
      if (nextSerialized === lastSerializedRef.current) return;
      lastSerializedRef.current = nextSerialized;
      ctx.onChange(nextSerialized);

      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => {
        ctx.onSave();
      }, settingsRef.current.autoSaveDelayMs);
    }, delayMs);
  };

  const handleChange = (
    elements: readonly ExcalidrawElementLike[],
    appState: Record<string, unknown>,
    files: Record<string, unknown>
  ) => {
    if (applyingRemoteRef.current) return;
    pendingSceneRef.current = { elements, appState, files };

    const sel = (appState.selectedElementIds ?? {}) as Record<string, true>;
    if (toldSelectionRef.current.shouldTell(sel as never)) {
      awarenessRef.current?.setLocalStateField("selection", sel);
    }

    throttledPublishRef.current?.();
    scheduleDiskFlush(pointerDownRef.current ? 600 : 350);
  };

  useEffect(() => {
    const el = hostRef.current;
    if (!el) return;

    const onTouchStart = (e: TouchEvent) => {
      if (e.touches.length === 1) {
        const current = apiRef.current?.getSceneElementsIncludingDeleted?.() ?? [];
        preTouchIdsRef.current = new Set(current.map((item) => item.id));
      } else if (e.touches.length >= 2 && preTouchIdsRef.current && apiRef.current) {
        // Two-finger pinch started in pencil mode: drop any tiny stray dot
        // created by the first finger before the second finger landed.
        const beforeIds = preTouchIdsRef.current;
        preTouchIdsRef.current = null;
        const appState = apiRef.current.getAppState?.() ?? {};
        const activeTool = (appState.activeTool as { type?: string } | undefined)?.type;
        if (activeTool !== "freedraw") return;
        const current = apiRef.current.getSceneElementsIncludingDeleted?.() ?? [];
        let cleaned = false;
        const next = current.map((item) => {
          if (
            !item.isDeleted &&
            !beforeIds.has(item.id) &&
            item.type === "freedraw" &&
            Array.isArray(item.points) &&
            item.points.length <= 4
          ) {
            cleaned = true;
            const v = typeof item.version === "number" ? item.version : 0;
            return { ...item, isDeleted: true, version: v + 1 };
          }
          return item;
        });
        if (cleaned) {
          apiRef.current.updateScene({
            elements: next,
            captureUpdate: CaptureUpdateAction.NEVER,
          });
        }
      }
    };
    const onTouchEnd = (e: TouchEvent) => {
      if (e.touches.length === 0) preTouchIdsRef.current = null;
    };

    el.addEventListener("touchstart", onTouchStart, { capture: true, passive: true });
    el.addEventListener("touchend", onTouchEnd, { capture: true, passive: true });
    el.addEventListener("touchcancel", onTouchEnd, { capture: true, passive: true });
    return () => {
      el.removeEventListener("touchstart", onTouchStart, { capture: true });
      el.removeEventListener("touchend", onTouchEnd, { capture: true });
      el.removeEventListener("touchcancel", onTouchEnd, { capture: true });
    };
  }, []);

  return React.createElement(
    "div",
    {
      ref: hostRef,
      className: "rn-excalidraw-host",
      style: {
        width: "100%",
        height: "100%",
        position: "relative",
      },
    },
    React.createElement(Excalidraw, {
      onExcalidrawAPI: (api: unknown) => {
        apiRef.current = api as ExcalidrawApiLike;
      },
      initialData: {
        elements: initialScene.current.elements as never,
        appState: initialScene.current.appState as never,
        files: initialScene.current.files as never,
      },
      theme,
      gridModeEnabled: settings.gridModeEnabled,
      zenModeEnabled: settings.zenModeEnabled,
      onPointerUpdate: (payload) => {
        const wasDown = pointerDownRef.current;
        pointerDownRef.current = payload.button === "down";
        if (wasDown && !pointerDownRef.current) {
          scheduleDiskFlush(200);
        }
        batcherRef.current?.push(payload.pointer, payload.button);
      },
      onChange: (elements, appState, files) =>
        handleChange(
          elements as readonly ExcalidrawElementLike[],
          appState as unknown as Record<string, unknown>,
          files as unknown as Record<string, unknown>
        ),
    })
  );
}

export class RnExcalidrawEditorElement extends HTMLElement {
  private root: Root | null = null;
  private _rnContext: EditorHostContext | null = null;
  private renderedKey = "";

  get rnContext(): EditorHostContext | null {
    return this._rnContext;
  }

  set rnContext(next: EditorHostContext | null) {
    this._rnContext = next;
    if (!next) return;
    const key = `${next.vaultPath}|${next.relPath}|${next.theme}`;
    if (key === this.renderedKey) return;
    this.renderedKey = key;
    this.render();
  }

  connectedCallback() {
    this.style.display = "block";
    this.style.width = "100%";
    this.style.height = "100%";
    this.render();
  }

  disconnectedCallback() {
    this.root?.unmount();
    this.root = null;
    this.renderedKey = "";
  }

  private render() {
    if (!this.isConnected || !this._rnContext) return;
    if (!this.root) this.root = createRoot(this);
    this.root.render(
      React.createElement(ExcalidrawEditorView, {
        ctx: this._rnContext,
        theme: this._rnContext.theme,
      })
    );
  }
}

export const EXCALIDRAW_TAG = "rn-excalidraw-editor";

export function defineExcalidrawElement() {
  if (typeof customElements !== "undefined" && !customElements.get(EXCALIDRAW_TAG)) {
    customElements.define(EXCALIDRAW_TAG, RnExcalidrawEditorElement);
  }
}
