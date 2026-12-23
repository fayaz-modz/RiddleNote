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
import { attachExcalidrawGestures } from "./gestures";
import {
  DRAFT_VERSION,
  DRAFT_VERSION_NONCE,
  LIVE_DRAFT_SHAPE_TYPES,
  PREVIEW_INTERVAL_MS,
  isDraftElement,
} from "./deltaCodec";

interface ExcalidrawApiLike {
  updateScene: (opts: {
    elements?: ExcalidrawElementLike[];
    collaborators?: Map<string, Record<string, unknown>>;
    appState?: Record<string, unknown>;
    captureUpdate?: unknown;
    animateTransforms?: boolean | { collaboratorId: string };
  }) => void;
  updateCollaboratorPointer?: (socketId: string, payload: unknown) => void;
  getSceneElementsIncludingDeleted?: () => readonly ExcalidrawElementLike[];
  getAppState?: () => Record<string, unknown>;
  setActiveTool?: (tool: { type: string; locked?: boolean }) => void;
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

const EXCALIDRAW_PREFS_KEY = "rn:excalidraw-prefs";
const DEFAULT_PATTERN_SIZE = 20;

type BgPattern = "none" | "dots" | "grid" | "lined";

interface CanvasUiPrefs {
  bgPattern: BgPattern;
  snapToGrid: boolean;
  snapToObjects: boolean;
}

const DEFAULT_UI_PREFS: CanvasUiPrefs = {
  bgPattern: "none",
  snapToGrid: false,
  snapToObjects: false,
};

function loadCanvasUiPrefs(): CanvasUiPrefs {
  try {
    const raw = localStorage.getItem(EXCALIDRAW_PREFS_KEY);
    if (!raw) return DEFAULT_UI_PREFS;
    const parsed = JSON.parse(raw) as Partial<CanvasUiPrefs>;
    const bg = parsed.bgPattern;
    return {
      bgPattern: bg === "dots" || bg === "grid" || bg === "lined" ? bg : "none",
      snapToGrid: Boolean(parsed.snapToGrid),
      snapToObjects: Boolean(parsed.snapToObjects),
    };
  } catch {
    return DEFAULT_UI_PREFS;
  }
}

function saveCanvasUiPrefs(patch: Partial<CanvasUiPrefs>) {
  try {
    const raw = localStorage.getItem(EXCALIDRAW_PREFS_KEY);
    const cur = raw ? (JSON.parse(raw) as Record<string, unknown>) : {};
    localStorage.setItem(EXCALIDRAW_PREFS_KEY, JSON.stringify({ ...cur, ...patch }));
  } catch {
    // ignore storage errors
  }
}
const PERSISTED_PREF_KEYS = [
  "currentItemStrokeColor",
  "currentItemBackgroundColor",
  "currentItemFillStyle",
  "currentItemStrokeWidthKey",
  "currentItemStrokeStyle",
  "currentItemRoughness",
  "currentItemOpacity",
  "currentItemStartArrowhead",
  "currentItemEndArrowhead",
  "currentItemRoundness",
  "currentItemArrowType",
  "currentItemStrokeVariability",
  "currentItemFontFamily",
  "currentItemFontSize",
  "currentItemTextAlign",
  "currentItemStickynoteStrokeColor",
  "currentItemStickynoteBackgroundColor",
  "penMode",
] as const;

function loadExcalidrawPrefs(): Record<string, unknown> {
  try {
    const raw = localStorage.getItem(EXCALIDRAW_PREFS_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, unknown> = {};
    for (const key of PERSISTED_PREF_KEYS) {
      if (parsed[key] !== undefined) out[key] = parsed[key];
    }
    return out;
  } catch {
    return {};
  }
}

function pickExcalidrawPrefs(appState: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const key of PERSISTED_PREF_KEYS) {
    if (appState[key] !== undefined) out[key] = appState[key];
  }
  return out;
}

function hostElRefNotify(el: HTMLElement | null, active: boolean) {
  el?.dispatchEvent(
    new CustomEvent("rn-fullscreen", {
      bubbles: true,
      composed: true,
      detail: { active },
    })
  );
}

function sceneVersionSig(elements: readonly ExcalidrawElementLike[]): string {
  return elements
    .map((el) => `${el.id}:${el.version ?? 0}:${el.versionNonce ?? 0}`)
    .join(",");
}

function truthySelection(sel: Record<string, unknown> | undefined): Record<string, true> {
  const out: Record<string, true> = {};
  if (!sel) return out;
  for (const k of Object.keys(sel)) {
    if (sel[k]) out[k] = true;
  }
  return out;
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
  const initialScene = useRef(parseScene(ctx.content));
  const lastCollabKeyRef = useRef("");
  const lastSerializedVersionRef = useRef(sceneVersionSig(initialScene.current.elements));
  const hasUserInteractedRef = useRef(false);
  const dirtyForDiskRef = useRef(false);
  const pointerDownRef = useRef(false);
  const pointerTypeRef = useRef("");
  const multiTouchActiveRef = useRef(false);
  const peerLiveElsRef = useRef(new Map<number, Map<string, ExcalidrawElementLike>>());
  const activePreviewIdsRef = useRef(new Set<string>());
  const previewSentAtRef = useRef(0);
  const lastPreviewSigRef = useRef("");
  const lastLiveActiveRef = useRef(false);
  const liveFlushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const durableSceneRef = useRef<ExcalidrawElementLike[] | null>(null);
  const lastRemoteSceneSigRef = useRef("");
  const durableRevRef = useRef(0);
  const flushedRevRef = useRef(0);
  const sessionAckDiskRef = useRef<((content: string) => void) | null>(null);
  const sessionSendPreviewRef = useRef<((patch: unknown | null) => void) | null>(null);
  const suppressedStrokeIdsRef = useRef<Set<string>>(new Set());
  const hostRef = useRef<HTMLDivElement | null>(null);
  const diskTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pointerEndTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const applyingRemoteRef = useRef(false);
  const remoteApplySeqRef = useRef(0);
  const lastSerializedRef = useRef(ctx.content);
  const prefsTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastPrefsJsonRef = useRef(JSON.stringify(loadExcalidrawPrefs()));
  const initialPrefsRef = useRef<Record<string, unknown>>(loadExcalidrawPrefs());
  const pendingSceneRef = useRef<{
    elements: readonly ExcalidrawElementLike[];
    appState: Record<string, unknown>;
    files: Record<string, unknown>;
  } | null>(null);
  const settingsRef = useRef<ExcalidrawSettings>(DEFAULT_SETTINGS);
  const [settings, setSettings] = useState<ExcalidrawSettings>(DEFAULT_SETTINGS);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [uiPrefs, setUiPrefs] = useState<CanvasUiPrefs>(() => loadCanvasUiPrefs());
  const bgLayerRef = useRef<HTMLDivElement | null>(null);
  const menuWrapRef = useRef<HTMLDivElement | null>(null);

  const updateUiPrefs = (patch: Partial<CanvasUiPrefs>) => {
    setUiPrefs((prev) => {
      const next = { ...prev, ...patch };
      saveCanvasUiPrefs(patch);
      if (apiRef.current) {
        const appPatch: Record<string, unknown> = {};
        if (patch.snapToGrid !== undefined) appPatch.gridModeEnabled = next.snapToGrid;
        if (patch.snapToObjects !== undefined) appPatch.objectsSnapModeEnabled = next.snapToObjects;
        if (patch.bgPattern !== undefined) {
          appPatch.viewBackgroundColor = next.bgPattern === "none" ? "#ffffff" : "transparent";
        }
        if (Object.keys(appPatch).length > 0) {
          apiRef.current.updateScene({
            appState: appPatch,
            captureUpdate: CaptureUpdateAction.NEVER,
          });
        }
      }
      return next;
    });
  };

  const syncBgPatternTransform = (appState: Record<string, unknown>) => {
    const el = bgLayerRef.current;
    if (!el) return;
    const zoom = Number((appState.zoom as { value?: number } | undefined)?.value ?? 1) || 1;
    const scrollX = Number(appState.scrollX ?? 0);
    const scrollY = Number(appState.scrollY ?? 0);
    const step = DEFAULT_PATTERN_SIZE * zoom;
    const ox = ((scrollX * zoom) % step + step) % step;
    const oy = ((scrollY * zoom) % step + step) % step;
    el.style.setProperty("--rn-bg-size", `${step}px`);
    el.style.setProperty("--rn-bg-ox", `${ox}px`);
    el.style.setProperty("--rn-bg-oy", `${oy}px`);
  };

  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (menuWrapRef.current && e.target instanceof Node && !menuWrapRef.current.contains(e.target)) {
        setMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenuOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  const toggleFullscreen = () => {
    setIsFullscreen((prev) => {
      const next = !prev;
      if (next) document.body.dataset.rnExcalidrawFs = "true";
      else delete document.body.dataset.rnExcalidrawFs;
      hostElRefNotify(hostRef.current, next);
      requestAnimationFrame(() => {
        window.dispatchEvent(new Event("resize"));
      });
      return next;
    });
  };

  useEffect(() => {
    if (!isFullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setIsFullscreen(false);
        delete document.body.dataset.rnExcalidrawFs;
        hostElRefNotify(hostRef.current, false);
        requestAnimationFrame(() => window.dispatchEvent(new Event("resize")));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isFullscreen]);

  useEffect(() => {
    return () => {
      delete document.body.dataset.rnExcalidrawFs;
      hostElRefNotify(hostRef.current, false);
    };
  }, []);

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

  const applyRemoteUpdate = (opts: {
    elements?: ExcalidrawElementLike[];
    collaborators?: Map<string, Record<string, unknown>>;
    animateTransforms?: boolean | { collaboratorId: string };
  }) => {
    if (!apiRef.current) return;
    // Collaborator-only updates (cursor/selection) don't touch elements, so never
    // arm the element echo guard for them (otherwise local Backspace/edits get dropped).
    if (!opts.elements) {
      apiRef.current.updateScene({
        ...opts,
        captureUpdate: CaptureUpdateAction.NEVER,
      });
      return;
    }
    const seq = ++remoteApplySeqRef.current;
    applyingRemoteRef.current = true;
    apiRef.current.updateScene({
      ...opts,
      captureUpdate: CaptureUpdateAction.NEVER,
    });
    requestAnimationFrame(() => {
      setTimeout(() => {
        if (remoteApplySeqRef.current === seq) {
          applyingRemoteRef.current = false;
        }
      }, 0);
    });
  };

  const isPeerLiveElement = (el: ExcalidrawElementLike): boolean => {
    if (!el?.id || peerLiveElsRef.current.size === 0) return false;
    const k = elemKey(el);
    for (const map of peerLiveElsRef.current.values()) {
      const live = map.get(el.id);
      if (live && elemKey(live) === k) return true;
    }
    return false;
  };

  // Merge live non-draft, non-peer-preview elements from Excalidraw into `base` so remote
  // overlays, map reconciles, and disk flushes NEVER revert local strokes/deletes
  // and NEVER promote a peer's ephemeral live preview into durable state.
  const mergeLatestDurableElements = (
    base: readonly ExcalidrawElementLike[]
  ): ExcalidrawElementLike[] => {
    const live = apiRef.current?.getSceneElementsIncludingDeleted?.();
    if (!live || live.length === 0) {
      return base.filter(
        (el) => el?.id && !isDraftElement(el) && !suppressedStrokeIdsRef.current.has(el.id)
      );
    }
    const byId = new Map<string, ExcalidrawElementLike>();
    const order: string[] = [];
    for (const el of base) {
      if (!el?.id || isDraftElement(el) || suppressedStrokeIdsRef.current.has(el.id)) continue;
      if (!byId.has(el.id)) order.push(el.id);
      byId.set(el.id, el);
    }
    for (const el of live) {
      if (
        !el?.id ||
        isDraftElement(el) ||
        suppressedStrokeIdsRef.current.has(el.id) ||
        isPeerLiveElement(el)
      ) {
        continue;
      }
      const prev = byId.get(el.id);
      if (!prev) {
        order.push(el.id);
        byId.set(el.id, el);
        continue;
      }
      const pv = typeof prev.version === "number" ? prev.version : 0;
      const lv = typeof el.version === "number" ? el.version : 0;
      const pn = typeof prev.versionNonce === "number" ? prev.versionNonce : 0;
      const ln = typeof el.versionNonce === "number" ? el.versionNonce : 0;
      if (lv > pv || (lv === pv && ln !== pn && Number(el.updated ?? 0) >= Number(prev.updated ?? 0))) {
        byId.set(el.id, el);
      }
    }
    return order.map((id) => byId.get(id)!).filter(Boolean);
  };

  const applySceneUpdateRemote = (
    elements: ExcalidrawElementLike[],
    animateCollaboratorId?: number
  ) => {
    applyRemoteUpdate({
      elements,
      ...(animateCollaboratorId !== undefined
        ? { animateTransforms: { collaboratorId: String(animateCollaboratorId) } }
        : {}),
    });
  };

  const liveNewElement = (
    appState?: Record<string, unknown>
  ): ExcalidrawElementLike | null => {
    const newEl = (apiRef.current?.getAppState?.()?.newElement ?? appState?.newElement) as
      | ExcalidrawElementLike
      | null
      | undefined;
    if (!newEl?.id || suppressedStrokeIdsRef.current.has(newEl.id)) return null;
    if (newEl.type === "freedraw") {
      return Array.isArray(newEl.points) && newEl.points.length > 0 ? newEl : null;
    }
    if (typeof newEl.type === "string" && LIVE_DRAFT_SHAPE_TYPES.has(newEl.type)) {
      return newEl;
    }
    return null;
  };

  const liveNewFreedraw = (
    appState?: Record<string, unknown>
  ): ExcalidrawElementLike | null => {
    const el = liveNewElement(appState);
    return el && el.type === "freedraw" ? el : null;
  };

  const clearLiveOverlaysOut = () => {
    if (liveFlushTimerRef.current) {
      clearTimeout(liveFlushTimerRef.current);
      liveFlushTimerRef.current = null;
    }
    lastPreviewSigRef.current = "";
    if (lastLiveActiveRef.current) {
      lastLiveActiveRef.current = false;
      sessionSendPreviewRef.current?.(null);
    }
  };

  const sendLiveElementsNow = (
    elements?: readonly ExcalidrawElementLike[],
    appState?: Record<string, unknown>
  ) => {
    const send = sessionSendPreviewRef.current;
    if (!send || multiTouchActiveRef.current) return;
    const list = elements ?? pendingSceneRef.current?.elements ?? [];
    const liveNew = liveNewElement(appState);
    const byId = new Map<string, ExcalidrawElementLike>();
    const minFreedrawPts = pointerTypeRef.current === "touch" ? 4 : 2;

    for (const el of list) {
      if (
        !el?.id ||
        isDraftElement(el) ||
        suppressedStrokeIdsRef.current.has(el.id) ||
        isPeerLiveElement(el)
      ) {
        continue;
      }
      if (
        el.type === "freedraw" &&
        !elMapRef.current?.get(el.id) &&
        (!Array.isArray(el.points) || el.points.length < minFreedrawPts)
      ) {
        continue;
      }
      if (lastVersionsRef.current.get(el.id) !== elemKey(el)) {
        byId.set(el.id, el);
      }
    }
    if (liveNew && !byId.has(liveNew.id)) {
      if (
        liveNew.type !== "freedraw" ||
        (Array.isArray(liveNew.points) && liveNew.points.length >= minFreedrawPts)
      ) {
        byId.set(liveNew.id, liveNew);
      }
    }

    if (byId.size === 0) return;
    const payloadEls = Array.from(byId.values()).map((el) => ({ ...el }));
    // Include point count + dimensions + bindings in signature so mutations inside
    // in-progress freedraw/linear/shape elements always emit even at constant version.
    const sig = payloadEls
      .map((el) => {
        const ptLen = Array.isArray(el.points) ? el.points.length : 0;
        return `${el.id}:${elemKey(el)}:${el.x},${el.y},${el.width},${el.height}:${el.angle ?? 0}:${ptLen}:${el.isDeleted ? 1 : 0}`;
      })
      .join("|");
    if (sig === lastPreviewSigRef.current) return;

    previewSentAtRef.current = Date.now();
    lastPreviewSigRef.current = sig;
    lastLiveActiveRef.current = true;
    // Flush pointer sample right before the live element frame so the remote
    // cursor and the item it drags/draws stay locked together.
    batcherRef.current?.flush();
    send({ e: payloadEls });
  };

  const scheduleLiveElements = (
    elements?: readonly ExcalidrawElementLike[],
    appState?: Record<string, unknown>
  ) => {
    if (multiTouchActiveRef.current) return;
    const elapsed = Date.now() - previewSentAtRef.current;
    if (elapsed >= PREVIEW_INTERVAL_MS) {
      if (liveFlushTimerRef.current) {
        clearTimeout(liveFlushTimerRef.current);
        liveFlushTimerRef.current = null;
      }
      sendLiveElementsNow(elements, appState);
      return;
    }
    if (liveFlushTimerRef.current) return;
    liveFlushTimerRef.current = setTimeout(() => {
      liveFlushTimerRef.current = null;
      const pending = pendingSceneRef.current;
      if (pointerDownRef.current || liveNewElement(pending?.appState)) {
        sendLiveElementsNow(pending?.elements, pending?.appState);
      }
    }, Math.max(8, PREVIEW_INTERVAL_MS - elapsed));
  };

  const buildDisplayElements = (durableEls: readonly ExcalidrawElementLike[]) => {
    const overlay = new Map<string, ExcalidrawElementLike>();
    for (const peerMap of peerLiveElsRef.current.values()) {
      for (const [id, el] of peerMap.entries()) {
        if (!suppressedStrokeIdsRef.current.has(id)) {
          overlay.set(id, el);
        }
      }
    }
    const nextPreviewIds = new Set<string>();
    if (overlay.size === 0) {
      activePreviewIdsRef.current = nextPreviewIds;
      return [...durableEls];
    }
    const out: ExcalidrawElementLike[] = durableEls.map((el) => {
      if (pointerDownRef.current) return el;
      const live = overlay.get(el.id);
      if (live) {
        nextPreviewIds.add(el.id);
        return live;
      }
      return el;
    });
    const presentIds = new Set(out.map((e) => e.id));
    for (const [id, live] of overlay.entries()) {
      if (!presentIds.has(id) && !pointerDownRef.current) {
        nextPreviewIds.add(id);
        out.push(live);
      }
    }
    activePreviewIdsRef.current = nextPreviewIds;
    return sortByIndex(out);
  };

  const publishPendingElements = (forceCommit = false, ignoreNewElement = false) => {
    const pending = pendingSceneRef.current;
    const elMap = elMapRef.current;
    if (!pending || !elMap) return;

    const liveNew = ignoreNewElement ? null : liveNewElement(pending.appState);
    const stillInteracting = Boolean(liveNew) || (!forceCommit && pointerDownRef.current);

    // Layer 1: While dragging / drawing / resizing / adjusting arrows, emit exact
    // unmodified elements over the 1-slot latest-wins LivePreview stream (no Y.Doc, no disk).
    if (stillInteracting) {
      scheduleLiveElements(pending.elements, pending.appState);
      return;
    }

    // Layer 2: Commit final durable state atomically inside a single Yjs transaction.
    const changedEls: Array<{ el: ExcalidrawElementLike; verKey: string }> = [];
    for (const el of pending.elements) {
      if (
        !el?.id ||
        isDraftElement(el) ||
        suppressedStrokeIdsRef.current.has(el.id) ||
        isPeerLiveElement(el)
      ) {
        continue;
      }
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

    if (changedEls.length === 0) {
      if (forceCommit) clearLiveOverlaysOut();
      return;
    }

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
    clearLiveOverlaysOut();
    const cleanDurable = pending.elements.filter(
      (el) =>
        !isDraftElement(el) &&
        !suppressedStrokeIdsRef.current.has(el.id) &&
        !isPeerLiveElement(el)
    );
    durableSceneRef.current = cleanDurable;
    lastRemoteSceneSigRef.current = sceneVersionSig(cleanDurable);
    durableRevRef.current += 1;
    dirtyForDiskRef.current = true;
  };

  useEffect(() => {
    const publish = throttleCollabUpdate(() => {
      publishPendingElements();
    });
    throttledPublishRef.current = publish as (() => void) & { cancel?: () => void };

    const batcher = new PointerBatcher((batch) => {
      const p = batch.pointer as { x?: number; y?: number };
      const compact = {
        p: [Math.round((p?.x ?? 0) * 10) / 10, Math.round((p?.y ?? 0) * 10) / 10],
        b: batch.button === "down" ? 1 : 0,
      };
      awarenessRef.current?.setLocalStateField("pointerBatch", compact);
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
    const boundOnChange = ctx.onChange;
    const boundOnSave = ctx.onSave;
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
      sessionAckDiskRef.current = session.ackDiskSaved ?? null;
      sessionSendPreviewRef.current =
        session.sendPreview ?? ((patch) => session.awareness.setLocalStateField("preview", patch));
      toldSelectionRef.current.reset();
      const localClientId = (session.ydoc as unknown as { clientID?: number }).clientID;

      const renderDisplayOverlay = (animateCollaboratorId?: number) => {
        if (stopped || !apiRef.current || pointerDownRef.current) return;
        const base = mergeLatestDurableElements(durableSceneRef.current ?? []);
        durableSceneRef.current = base;
        lastRemoteSceneSigRef.current = sceneVersionSig(base);
        applySceneUpdateRemote(buildDisplayElements(base), animateCollaboratorId);
      };

      const unsubPreview = session.onPreview?.((cid, patch) => {
        if (stopped || cid === localClientId) return;
        const rec = patch as { e?: unknown } | null;
        if (rec && Array.isArray(rec.e) && rec.e.length > 0) {
          const map = new Map<string, ExcalidrawElementLike>();
          for (const raw of rec.e) {
            if (raw && typeof raw === "object" && "id" in raw && typeof (raw as { id?: unknown }).id === "string") {
              const el = raw as ExcalidrawElementLike;
              if (!suppressedStrokeIdsRef.current.has(el.id)) {
                map.set(el.id, el);
              }
            }
          }
          if (map.size > 0) {
            peerLiveElsRef.current.set(cid, map);
            renderDisplayOverlay(cid);
            return;
          }
        }
        if (peerLiveElsRef.current.delete(cid)) {
          renderDisplayOverlay();
        }
      });

      const syncCollaborators = () => {
        if (stopped || !apiRef.current) return;
        const states = session.awareness.getStates();
        const collaborators = new Map<string, Record<string, unknown>>();
        const keyParts: string[] = [];
        const knownPeers = new Map<string, string>();
        for (const p of ctx.plugin.sync.getPeers(share.id)) {
          if (p.nodeId && p.name) knownPeers.set(p.nodeId, p.name);
        }
        for (const [cid, state] of states.entries()) {
          if (cid === localClientId) continue;
          const user = (state?.user ?? {}) as { name?: string; nodeId?: string };
          const selectedElementIds = (state?.selection ?? undefined) as
            | Record<string, true>
            | undefined;
          const syncedName = user.nodeId ? knownPeers.get(user.nodeId) : undefined;
          const username =
            syncedName ||
            (user.name && user.name !== "RiddleNote" ? user.name : "") ||
            user.nodeId?.slice(0, 6) ||
            `Peer ${cid}`;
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
          applyRemoteUpdate({ collaborators });
        }

        const seenClients = new Set<number>();
        for (const [cid, state] of states.entries()) {
          if (cid === localClientId) continue;
          seenClients.add(cid);
          const pb = state?.pointerBatch as {
            p?: [number, number];
            b?: number;
            pointer?: unknown;
            button?: "up" | "down";
          } | undefined;
          const ptr = Array.isArray(pb?.p)
            ? { x: pb.p[0], y: pb.p[1], tool: "pointer" }
            : pb?.pointer;
          const btn: "up" | "down" = pb?.b === 1 ? "down" : (pb?.button ?? "up");
          if (ptr && apiRef.current.updateCollaboratorPointer) {
            apiRef.current.updateCollaboratorPointer(String(cid), {
              pointer: ptr,
              button: btn,
              withScene: true,
              samples: [],
            });
          }
        }
        let evicted = false;
        for (const cid of Array.from(peerLiveElsRef.current.keys())) {
          if (!seenClients.has(cid)) {
            peerLiveElsRef.current.delete(cid);
            evicted = true;
          }
        }
        if (evicted) {
          renderDisplayOverlay();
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

        const sortedRemote = sortByIndex(remoteEls);
        let changed = false;
        const changedIds = new Set<string>();
        for (const el of sortedRemote) {
          if (!el?.id || isDraftElement(el)) continue;
          const k = elemKey(el);
          if (lastVersionsRef.current.get(el.id) !== k) {
            lastVersionsRef.current.set(el.id, k);
            changedIds.add(el.id);
            changed = true;
          }
        }
        if (!changed) return;

        // Evict any peer live preview whose durable element just committed or deleted.
        for (const [cid, map] of peerLiveElsRef.current.entries()) {
          for (const id of changedIds) map.delete(id);
          if (map.size === 0) peerLiveElsRef.current.delete(cid);
        }

        const localDurable = mergeLatestDurableElements(durableSceneRef.current ?? []);
        const localAppState = apiRef.current.getAppState?.() ?? {};
        const merged = reconcileElements(
          localDurable as never,
          sortedRemote as never,
          localAppState as never
        ) as unknown as ExcalidrawElementLike[];

        durableSceneRef.current = merged;
        lastRemoteSceneSigRef.current = sceneVersionSig(merged);
        durableRevRef.current += 1;
        dirtyForDiskRef.current = true;
        applySceneUpdateRemote(buildDisplayElements(merged));
        scheduleDiskFlush(1000);
      };

      const onMapChange = () => applyFromMap();
      elMap.observe(onMapChange);

      const unsubReconnect = session.onReconnect?.(() => {
        if (!stopped) {
          applyFromMap();
          syncCollaborators();
        }
      });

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
        unsubReconnect?.();
        unsubPreview?.();
        session.awareness.off("change", syncCollaborators);
        if (liveFlushTimerRef.current) {
          clearTimeout(liveFlushTimerRef.current);
          liveFlushTimerRef.current = null;
        }
        awarenessRef.current = null;
        sessionAckDiskRef.current = null;
        sessionSendPreviewRef.current = null;
        peerLiveElsRef.current.clear();
        activePreviewIdsRef.current.clear();
        ydocRef.current = null;
        elMap.unobserve(onMapChange);
        elMapRef.current = null;
        session.stop();
      };
    })();

    return () => {
      stopped = true;
      // Ordered flushAndStop: commit final edits and ack disk BEFORE tearing down the session.
      if (diskTimerRef.current) clearTimeout(diskTimerRef.current);
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      if (prefsTimerRef.current) clearTimeout(prefsTimerRef.current);
      if (pointerEndTimerRef.current) {
        clearTimeout(pointerEndTimerRef.current);
        pointerEndTimerRef.current = null;
      }
      publishPendingElements(true, true);
      const pending = pendingSceneRef.current;
      const durablePending = mergeLatestDurableElements(
        durableSceneRef.current ?? pending?.elements ?? []
      );
      if (
        (hasUserInteractedRef.current || dirtyForDiskRef.current) &&
        sceneVersionSig(durablePending) !== lastSerializedVersionRef.current
      ) {
        const flushed = serializeScene({
          type: "excalidraw",
          version: 2,
          source: "riddlenote-excalidraw",
          elements: durablePending,
          appState: apiRef.current?.getAppState?.() ?? pending?.appState ?? {},
          files: pending?.files ?? initialScene.current.files,
        });
        if (flushed && flushed !== lastSerializedRef.current) {
          lastSerializedRef.current = flushed;
          lastSerializedVersionRef.current = sceneVersionSig(durablePending);
          boundOnChange(flushed);
          boundOnSave();
          sessionAckDiskRef.current?.(flushed);
        }
      }
      sessionStop?.();
    };
  }, [ctx.vaultPath, ctx.relPath]);

  const scheduleDiskFlush = (delayMs: number) => {
    if (diskTimerRef.current) return;
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    diskTimerRef.current = setTimeout(() => {
      diskTimerRef.current = null;
      // Never drop a pending flush while the user is mid-stroke; reschedule so
      // continuous edits always land on disk once the stroke pauses or completes.
      if (pointerDownRef.current) {
        scheduleDiskFlush(600);
        return;
      }
      const revAtStart = durableRevRef.current;
      const els = mergeLatestDurableElements(
        durableSceneRef.current ?? pendingSceneRef.current?.elements ?? []
      );
      const versionSig = sceneVersionSig(els);
      const hasNewElements = versionSig !== lastSerializedVersionRef.current;
      if (!dirtyForDiskRef.current && durableRevRef.current <= flushedRevRef.current && !hasNewElements) {
        return;
      }
      if (!hasNewElements) {
        flushedRevRef.current = Math.max(flushedRevRef.current, revAtStart);
        dirtyForDiskRef.current = durableRevRef.current > flushedRevRef.current;
        return;
      }
      durableSceneRef.current = els;
      const appState = apiRef.current?.getAppState?.() ?? pendingSceneRef.current?.appState ?? {};
      const files = pendingSceneRef.current?.files ?? initialScene.current.files;
      const nextSerialized = serializeScene({
        type: "excalidraw",
        version: 2,
        source: "riddlenote-excalidraw",
        elements: els,
        appState,
        files,
      });
      lastSerializedVersionRef.current = versionSig;
      flushedRevRef.current = Math.max(flushedRevRef.current, revAtStart);
      dirtyForDiskRef.current = durableRevRef.current > flushedRevRef.current;
      if (nextSerialized !== lastSerializedRef.current) {
        lastSerializedRef.current = nextSerialized;
        ctx.onChange(nextSerialized);
        ctx.onSave();
        // Ack disk hash so Rust never treats this save as a new offline "1 up" edit.
        sessionAckDiskRef.current?.(nextSerialized);
      }
      if (dirtyForDiskRef.current) {
        scheduleDiskFlush(800);
      }
    }, delayMs);
  };

  const handleChange = (
    elements: readonly ExcalidrawElementLike[],
    appState: Record<string, unknown>,
    files: Record<string, unknown>
  ) => {
    syncBgPatternTransform(appState);

    const durableEls = elements.filter(
      (el) =>
        !isDraftElement(el) &&
        !suppressedStrokeIdsRef.current.has(el.id) &&
        !isPeerLiveElement(el)
    );
    const durableSig = sceneVersionSig(durableEls);
    const previewIds = activePreviewIdsRef.current;
    const isEchoOfRemote =
      !pointerDownRef.current &&
      (durableSig === lastRemoteSceneSigRef.current ||
        (previewIds.size > 0 &&
          durableSig ===
            sceneVersionSig((durableSceneRef.current ?? []).filter((el) => !previewIds.has(el.id)))));

    // Only skip callbacks that truly echo the remote scene we just applied;
    // never drop real local edits (e.g. Backspace delete or continuous strokes)
    // that happen during a peer's awareness frame.
    if (applyingRemoteRef.current && isEchoOfRemote) return;

    const sel = truthySelection(appState.selectedElementIds as Record<string, unknown> | undefined);
    if (toldSelectionRef.current.shouldTell(sel as never)) {
      const selKeys = Object.keys(sel);
      const nextSel: Record<string, true> =
        selKeys.length <= 12
          ? sel
          : Object.fromEntries(selKeys.slice(0, 12).map((k) => [k, true] as const));
      awarenessRef.current?.setLocalStateField("selection", nextSel);
    }

    const nextPrefs = pickExcalidrawPrefs(appState);
    const nextPrefsJson = JSON.stringify(nextPrefs);
    if (nextPrefsJson !== lastPrefsJsonRef.current) {
      lastPrefsJsonRef.current = nextPrefsJson;
      if (prefsTimerRef.current) clearTimeout(prefsTimerRef.current);
      prefsTimerRef.current = setTimeout(() => {
        saveCanvasUiPrefs(nextPrefs as Partial<CanvasUiPrefs>);
      }, 200);
    }

    if (isEchoOfRemote) return;

    pendingSceneRef.current = { elements, appState, files };
    if (pointerDownRef.current || liveNewElement(appState)) {
      if (!multiTouchActiveRef.current) {
        scheduleLiveElements(elements, appState);
      }
      return;
    }
    if (hasUserInteractedRef.current) {
      durableSceneRef.current = durableEls;
      durableRevRef.current += 1;
      dirtyForDiskRef.current = true;
    }
    throttledPublishRef.current?.();
    if (hasUserInteractedRef.current) {
      scheduleDiskFlush(1000);
    }
  };

  useEffect(() => {
    const el = hostRef.current;
    if (!el) return;

    const detachGestures = attachExcalidrawGestures({
      hostEl: el,
      draftVersion: DRAFT_VERSION,
      draftVersionNonce: DRAFT_VERSION_NONCE,
      getApi: () => apiRef.current,
      getLiveNewFreedraw: () => liveNewFreedraw(),
      onMultiTouchStart: (removedIds) => {
        multiTouchActiveRef.current = true;
        for (const id of removedIds) suppressedStrokeIdsRef.current.add(id);
        clearLiveOverlaysOut();
      },
      onMultiTouchEnd: () => {
        multiTouchActiveRef.current = false;
      },
      onTapDotsRemoved: (removedIds) => {
        for (const id of removedIds) suppressedStrokeIdsRef.current.add(id);
        clearLiveOverlaysOut();
        const elMap = elMapRef.current;
        if (!elMap) return;
        const write = () => {
          for (const id of removedIds) {
            const existing = elMap.get(id) as ExcalidrawElementLike | undefined;
            if (existing && !existing.isDeleted) {
              const del = { ...existing, isDeleted: true, version: Number(existing.version ?? 0) + 1 };
              lastVersionsRef.current.set(id, elemKey(del));
              elMap.set(id, del);
            }
          }
        };
        if (ydocRef.current?.transact) ydocRef.current.transact(write);
        else write();
        const curDurable = mergeLatestDurableElements(durableSceneRef.current ?? []);
        durableSceneRef.current = curDurable;
        lastRemoteSceneSigRef.current = sceneVersionSig(curDurable);
        durableRevRef.current += 1;
        dirtyForDiskRef.current = true;
        scheduleDiskFlush(1000);
      },
      onShapePreviewStart: (oldId) => {
        suppressedStrokeIdsRef.current.add(oldId);
        clearLiveOverlaysOut();
      },
      onShapeConverted: (oldId, shape, oldElement) => {
        suppressedStrokeIdsRef.current.add(oldId);
        clearLiveOverlaysOut();
        if (pendingSceneRef.current) {
          pendingSceneRef.current = {
            ...pendingSceneRef.current,
            elements: pendingSceneRef.current.elements.filter((item) => item.id !== oldId),
          };
        }
        const elMap = elMapRef.current;
        if (elMap) {
          const now = Date.now();
          const normalized: ExcalidrawElementLike = {
            ...shape,
            isDeleted: false,
            index: (shape.index ?? "a0") as string,
            version: Math.max(1, Number(shape.version ?? 1)),
            versionNonce:
              shape.versionNonce === DRAFT_VERSION_NONCE
                ? Math.floor(Math.random() * 2_000_000_000)
                : shape.versionNonce,
          };
          // Commit the new shape and a durable tombstone for oldId in a single Yjs
          // transaction so peers always drop the replaced stroke even if awareness lagged.
          const write = () => {
            const existing = elMap.get(oldId) as ExcalidrawElementLike | undefined;
            const base = existing ?? oldElement;
            const delVersion =
              Math.max(Number(existing?.version ?? 0), Number(oldElement?.version ?? 0)) + 1;
            const del: ExcalidrawElementLike = {
              ...(base ?? {
                id: oldId,
                type: "freedraw",
                x: 0,
                y: 0,
                width: 1,
                height: 1,
                angle: 0,
                strokeColor: "transparent",
                backgroundColor: "transparent",
                fillStyle: "solid",
                strokeWidth: 1,
                strokeStyle: "solid",
                roughness: 0,
                opacity: 0,
                groupIds: [],
                frameId: null,
                index: normalized.index,
                roundness: null,
                seed: 1,
                boundElements: null,
                link: null,
                locked: false,
                lastCommittedPoint: null,
              }),
              id: oldId,
              points: [],
              pressures: [],
              simulatePressure: true,
              isDeleted: true,
              version: Math.max(1, delVersion),
              versionNonce: Math.floor(Math.random() * 2_000_000_000),
              updated: now,
            };
            lastVersionsRef.current.set(normalized.id, elemKey(normalized));
            lastVersionsRef.current.set(oldId, elemKey(del));
            elMap.set(normalized.id, normalized);
            elMap.set(oldId, del);
          };
          if (ydocRef.current?.transact) ydocRef.current.transact(write);
          else write();
        }
        clearLiveOverlaysOut();
        const curDurable = (apiRef.current?.getSceneElementsIncludingDeleted?.() ?? []).filter(
          (item) => !isDraftElement(item) && !suppressedStrokeIdsRef.current.has(item.id)
        );
        durableSceneRef.current = curDurable;
        lastRemoteSceneSigRef.current = sceneVersionSig(curDurable);
        durableRevRef.current += 1;
        dirtyForDiskRef.current = true;
        scheduleDiskFlush(1000);
      },
    });

    const onPointerDownCapture = (e: PointerEvent) => {
      hasUserInteractedRef.current = true;
      pointerTypeRef.current = e.pointerType || "";
      if (!e.isPrimary) {
        multiTouchActiveRef.current = true;
        clearLiveOverlaysOut();
        return;
      }
      pointerDownRef.current = true;
      lastPreviewSigRef.current = "";
      previewSentAtRef.current = 0;
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
    };
    const onKeyDownCapture = () => {
      hasUserInteractedRef.current = true;
    };
    const onPointerEndCapture = () => {
      pointerDownRef.current = false;
      if (pointerEndTimerRef.current) clearTimeout(pointerEndTimerRef.current);
      // Wait one tick after Excalidraw's own pointerup handler so the final
      // committed stroke (all points + final version) is captured and sent.
      pointerEndTimerRef.current = setTimeout(() => {
        pointerEndTimerRef.current = null;
        if (!pointerDownRef.current && !liveNewElement()) {
          if (suppressedStrokeIdsRef.current.size > 0 && apiRef.current) {
            const cur = apiRef.current.getSceneElementsIncludingDeleted?.() ?? [];
            const cleaned = cur.filter((item) => !suppressedStrokeIdsRef.current.has(item.id));
            if (cleaned.length !== cur.length) {
              apiRef.current.updateScene({
                elements: cleaned,
                captureUpdate: CaptureUpdateAction.NEVER,
              });
            }
          }
          publishPendingElements(true);
          const mergedDurable = mergeLatestDurableElements(durableSceneRef.current ?? []);
          if (sceneVersionSig(mergedDurable) !== lastSerializedVersionRef.current) {
            durableSceneRef.current = mergedDurable;
            durableRevRef.current += 1;
            dirtyForDiskRef.current = true;
            scheduleDiskFlush(1000);
          }
        }
      }, 25);
    };

    el.addEventListener("pointerdown", onPointerDownCapture, { capture: true, passive: true });
    el.addEventListener("pointerup", onPointerEndCapture, { capture: true, passive: true });
    el.addEventListener("pointercancel", onPointerEndCapture, { capture: true, passive: true });
    window.addEventListener("pointerup", onPointerEndCapture, { capture: true, passive: true });
    window.addEventListener("pointercancel", onPointerEndCapture, { capture: true, passive: true });
    window.addEventListener("blur", onPointerEndCapture);
    el.addEventListener("keydown", onKeyDownCapture, { capture: true, passive: true });
    return () => {
      detachGestures();
      el.removeEventListener("pointerdown", onPointerDownCapture, { capture: true });
      el.removeEventListener("pointerup", onPointerEndCapture, { capture: true });
      el.removeEventListener("pointercancel", onPointerEndCapture, { capture: true });
      window.removeEventListener("pointerup", onPointerEndCapture, { capture: true });
      window.removeEventListener("pointercancel", onPointerEndCapture, { capture: true });
      window.removeEventListener("blur", onPointerEndCapture);
      el.removeEventListener("keydown", onKeyDownCapture, { capture: true });
      if (pointerEndTimerRef.current) {
        clearTimeout(pointerEndTimerRef.current);
        pointerEndTimerRef.current = null;
      }
    };
  }, []);

  return React.createElement(
    "div",
    {
      ref: hostRef,
      className: "rn-excalidraw-host",
      "data-fullscreen": isFullscreen ? "true" : undefined,
      "data-bg-pattern": uiPrefs.bgPattern,
      style: {
        width: isFullscreen ? "100vw" : "100%",
        height: isFullscreen ? "100dvh" : "100%",
        position: isFullscreen ? "fixed" : "relative",
        inset: isFullscreen ? "0" : undefined,
        zIndex: isFullscreen ? 950 : undefined,
      },
    },
    React.createElement("div", {
      ref: bgLayerRef,
      className: "rn-excalidraw-bg",
      "data-pattern": uiPrefs.bgPattern,
      "aria-hidden": true,
    }),
    React.createElement(Excalidraw, {
      onExcalidrawAPI: (api: unknown) => {
        apiRef.current = api as ExcalidrawApiLike;
      },
      initialData: {
        elements: initialScene.current.elements as never,
        appState: {
          ...initialScene.current.appState,
          ...initialPrefsRef.current,
          gridModeEnabled: uiPrefs.snapToGrid,
          objectsSnapModeEnabled: uiPrefs.snapToObjects,
          viewBackgroundColor: uiPrefs.bgPattern === "none" ? "#ffffff" : "transparent",
        } as never,
        files: initialScene.current.files as never,
      },
      theme,
      gridModeEnabled: uiPrefs.snapToGrid || settings.gridModeEnabled,
      objectsSnapModeEnabled: uiPrefs.snapToObjects,
      zenModeEnabled: settings.zenModeEnabled,
      renderTopRightUI: () =>
        React.createElement(
          "div",
          { ref: menuWrapRef, className: "rn-excalidraw-top-actions" },
          React.createElement(
            "button",
            {
              type: "button",
              className: "rn-excalidraw-fs-btn",
              onClick: () => setMenuOpen((o) => !o),
              title: "Canvas settings",
              "aria-label": "Canvas settings",
              "aria-expanded": menuOpen,
              "aria-pressed": menuOpen,
            },
            React.createElement(
              "svg",
              {
                width: 16,
                height: 16,
                viewBox: "0 0 256 256",
                fill: "currentColor",
                "aria-hidden": true,
              },
              React.createElement("path", {
                d: "M128,80a48,48,0,1,0,48,48A48.05,48.05,0,0,0,128,80Zm0,80a32,32,0,1,1,32-32A32,32,0,0,1,128,160Zm88-29.84q.06-2.16,0-4.32l14.92-18.64a8,8,0,0,0,1.48-7.06,107.21,107.21,0,0,0-10.88-26.25,8,8,0,0,0-6-3.93l-23.72-2.64q-1.48-1.56-3-3L186,40.54a8,8,0,0,0-3.94-6,107.71,107.71,0,0,0-26.25-10.87,8,8,0,0,0-7.06,1.49L130.16,40Q128,40,125.84,40L107.2,25.11a8,8,0,0,0-7.06-1.48A107.6,107.6,0,0,0,73.89,34.51a8,8,0,0,0-3.93,6L67.32,64.27q-1.56,1.49-3,3L40.54,70a8,8,0,0,0-6,3.94,107.71,107.71,0,0,0-10.87,26.25,8,8,0,0,0,1.49,7.06L40,125.84Q40,128,40,130.16L25.11,148.8a8,8,0,0,0-1.48,7.06,107.21,107.21,0,0,0,10.88,26.25,8,8,0,0,0,6,3.93l23.72,2.64q1.49,1.56,3,3L70,215.46a8,8,0,0,0,3.94,6,107.71,107.71,0,0,0,26.25,10.87,8,8,0,0,0,7.06-1.49L125.84,216q2.16.06,4.32,0l18.64,14.92a8,8,0,0,0,7.06,1.48,107.21,107.21,0,0,0,26.25-10.88,8,8,0,0,0,3.93-6l2.64-23.72q1.56-1.48,3-3L215.46,186a8,8,0,0,0,6-3.94,107.71,107.71,0,0,0,10.87-26.25,8,8,0,0,0-1.49-7.06Zm-16.1-6.5a73.93,73.93,0,0,1,0,8.68,8,8,0,0,0,1.74,5.48l14.19,17.73a91.57,91.57,0,0,1-6.23,15L187,173.11a8,8,0,0,0-5.1,2.64,74.11,74.11,0,0,1-6.14,6.14,8,8,0,0,0-2.64,5.1l-2.51,22.58a91.32,91.32,0,0,1-15,6.23l-17.74-14.19a8,8,0,0,0-5-1.75h-.48a73.93,73.93,0,0,1-8.68,0,8,8,0,0,0-5.48,1.74L100.45,215.8a91.57,91.57,0,0,1-15-6.23L82.89,187a8,8,0,0,0-2.64-5.1,74.11,74.11,0,0,1-6.14-6.14,8,8,0,0,0-5.1-2.64L46.43,170.6a91.32,91.32,0,0,1-6.23-15l14.19-17.74a8,8,0,0,0,1.74-5.48,73.93,73.93,0,0,1,0-8.68,8,8,0,0,0-1.74-5.48L40.2,100.45a91.57,91.57,0,0,1,6.23-15L69,82.89a8,8,0,0,0,5.1-2.64,74.11,74.11,0,0,1,6.14-6.14A8,8,0,0,0,82.89,69L85.4,46.43a91.32,91.32,0,0,1,15-6.23l17.74,14.19a8,8,0,0,0,5.48,1.74,73.93,73.93,0,0,1,8.68,0,8,8,0,0,0,5.48-1.74L155.55,40.2a91.57,91.57,0,0,1,15,6.23L173.11,69a8,8,0,0,0,2.64,5.1,74.11,74.11,0,0,1,6.14,6.14,8,8,0,0,0,5.1,2.64l22.58,2.51a91.32,91.32,0,0,1,6.23,15l-14.19,17.74A8,8,0,0,0,199.87,123.66Z",
              })
            )
          ),
          React.createElement(
            "button",
            {
              type: "button",
              className: "rn-excalidraw-fs-btn",
              onClick: toggleFullscreen,
              title: isFullscreen ? "Exit fullscreen" : "Fullscreen",
              "aria-label": isFullscreen ? "Exit fullscreen" : "Enter fullscreen",
              "aria-pressed": isFullscreen,
            },
            React.createElement(
              "svg",
              {
                width: 16,
                height: 16,
                viewBox: "0 0 256 256",
                fill: "currentColor",
                "aria-hidden": true,
              },
              isFullscreen
                ? React.createElement("path", {
                    d: "M160,96V48a8,8,0,0,1,16,0V88h40a8,8,0,0,1,0,16H168A8,8,0,0,1,160,96ZM88,152H48a8,8,0,0,0,0,16H88v40a8,8,0,0,0,16,0V160A8,8,0,0,0,88,152Zm80,0a8,8,0,0,0-8,8v48a8,8,0,0,0,16,0V168h40a8,8,0,0,0,0-16ZM96,48a8,8,0,0,0-8-8,8,8,0,0,0-8,8V88H40a8,8,0,0,0,0,16H88a8,8,0,0,0,8-8Z",
                  })
                : React.createElement("path", {
                    d: "M216,48V96a8,8,0,0,1-16,0V56H160a8,8,0,0,1,0-16h48A8,8,0,0,1,216,48ZM96,200H56V160a8,8,0,0,0-16,0v48a8,8,0,0,0,8,8H96a8,8,0,0,0,0-16Zm112-48a8,8,0,0,0-8,8v40H160a8,8,0,0,0,0,16h48a8,8,0,0,0,8-8V160A8,8,0,0,0,208,152ZM48,104a8,8,0,0,0,8-8V56H96a8,8,0,0,0,0-16H48a8,8,0,0,0-8,8V96A8,8,0,0,0,48,104Z",
                  })
            )
          ),
          menuOpen
            ? React.createElement(
                "div",
                { className: "rn-excalidraw-popover", role: "dialog", "aria-label": "Canvas settings" },
                React.createElement(
                  "div",
                  { className: "rn-excalidraw-pop-label" },
                  "Background"
                ),
                React.createElement(
                  "div",
                  { className: "rn-excalidraw-seg", role: "radiogroup", "aria-label": "Canvas background" },
                  (["none", "dots", "grid", "lined"] as const).map((pat) =>
                    React.createElement(
                      "button",
                      {
                        key: pat,
                        type: "button",
                        className: "rn-excalidraw-seg-btn",
                        role: "radio",
                        "aria-checked": uiPrefs.bgPattern === pat,
                        "data-active": uiPrefs.bgPattern === pat ? "true" : undefined,
                        onClick: () => updateUiPrefs({ bgPattern: pat }),
                      },
                      pat[0].toUpperCase() + pat.slice(1)
                    )
                  )
                ),
                React.createElement("div", { className: "rn-excalidraw-pop-sep" }),
                React.createElement(
                  "button",
                  {
                    type: "button",
                    className: "rn-excalidraw-toggle-row",
                    role: "switch",
                    "aria-checked": uiPrefs.snapToGrid,
                    onClick: () => updateUiPrefs({ snapToGrid: !uiPrefs.snapToGrid }),
                  },
                  React.createElement("span", null, "Snap to grid"),
                  React.createElement("span", {
                    className: "rn-excalidraw-switch",
                    "data-on": uiPrefs.snapToGrid ? "true" : undefined,
                  })
                ),
                React.createElement(
                  "button",
                  {
                    type: "button",
                    className: "rn-excalidraw-toggle-row",
                    role: "switch",
                    "aria-checked": uiPrefs.snapToObjects,
                    onClick: () => updateUiPrefs({ snapToObjects: !uiPrefs.snapToObjects }),
                  },
                  React.createElement("span", null, "Snap to objects"),
                  React.createElement("span", {
                    className: "rn-excalidraw-switch",
                    "data-on": uiPrefs.snapToObjects ? "true" : undefined,
                  })
                )
              )
            : null
        ),
      onPointerUpdate: (payload) => {
        const ptrCount = (payload as { pointersMap?: Map<unknown, unknown> }).pointersMap?.size ?? 0;
        if (ptrCount >= 2) {
          if (!multiTouchActiveRef.current) {
            multiTouchActiveRef.current = true;
            clearLiveOverlaysOut();
          }
          pointerDownRef.current = false;
          batcherRef.current?.push(payload.pointer, "up");
          return;
        }
        if (multiTouchActiveRef.current) {
          if (ptrCount === 0 && payload.button === "up") multiTouchActiveRef.current = false;
          pointerDownRef.current = false;
          batcherRef.current?.push(payload.pointer, "up");
          return;
        }
        const wasDown = pointerDownRef.current;
        pointerDownRef.current = payload.button === "down";
        if (payload.button === "down") {
          const pending = pendingSceneRef.current;
          if (pending?.elements) scheduleLiveElements(pending.elements, pending.appState);
        } else if (wasDown && !pointerDownRef.current) {
          scheduleDiskFlush(1000);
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
    const root = this.root;
    this.root = null;
    this.renderedKey = "";
    if (root) {
      queueMicrotask(() => root.unmount());
    }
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
