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

interface ExcalidrawApiLike {
  updateScene: (opts: {
    elements?: ExcalidrawElementLike[];
    collaborators?: Map<string, Record<string, unknown>>;
    appState?: Record<string, unknown>;
    captureUpdate?: unknown;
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

const DRAFT_WINDOW = 10;
const DRAFT_VERSION = 0;
const DRAFT_VERSION_NONCE = 2147483647;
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

function isDraftElement(el: ExcalidrawElementLike | null | undefined): boolean {
  return Boolean(el && el.version === DRAFT_VERSION && el.versionNonce === DRAFT_VERSION_NONCE);
}

interface PeerDraftBuffer {
  id: string;
  points: Array<number[] | undefined>;
  pressures: Array<number | undefined>;
  simulatePressure: boolean;
}

function buildDraftChunk(el: ExcalidrawElementLike): Record<string, unknown> {
  const rawPts = Array.isArray(el.points) ? (el.points as number[][]) : [];
  const rawPr = Array.isArray(el.pressures) ? (el.pressures as number[]) : [];
  const start = Math.max(0, rawPts.length - DRAFT_WINDOW);
  const flatPts: number[] = [];
  const pressures: number[] = [];
  const hasRealPressure = el.simulatePressure === false && rawPr.length > 0;
  for (let i = start; i < rawPts.length; i += 1) {
    const p = rawPts[i];
    if (!Array.isArray(p) || p.length < 2) continue;
    flatPts.push(Math.round(p[0] * 10) / 10, Math.round(p[1] * 10) / 10);
    if (hasRealPressure) {
      pressures.push(Math.round((rawPr[i] ?? 0.5) * 100) / 100);
    }
  }
  const chunk: Record<string, unknown> = {
    id: el.id,
    x: Math.round(((el.x as number) ?? 0) * 10) / 10,
    y: Math.round(((el.y as number) ?? 0) * 10) / 10,
    w: Math.round(((el.width as number) ?? 0) * 10) / 10,
    h: Math.round(((el.height as number) ?? 0) * 10) / 10,
    c: el.strokeColor ?? "#1e1e1e",
    sw: el.strokeWidth ?? 2,
    i: start,
    p: flatPts,
  };
  if (typeof el.opacity === "number" && el.opacity !== 100) chunk.op = el.opacity;
  if (typeof el.strokeStyle === "string" && el.strokeStyle !== "solid") chunk.ss = el.strokeStyle;
  if (el.strokeOptions && typeof el.strokeOptions === "object") {
    const so = el.strokeOptions as { streamline?: number; variability?: unknown };
    const compactSo: Record<string, number | string> = {};
    if (typeof so.streamline === "number") compactSo.s = Math.round(so.streamline * 100) / 100;
    if (typeof so.variability === "string") compactSo.v = so.variability;
    if (Object.keys(compactSo).length > 0) chunk.so = compactSo;
  }
  if (el.simulatePressure === false) chunk.sp = 0;
  if (hasRealPressure && pressures.length * 2 === flatPts.length) {
    chunk.pr = pressures;
  }
  return chunk;
}

function mergeDraftChunk(
  buffers: Map<number, PeerDraftBuffer>,
  cid: number,
  raw: Record<string, unknown>
): { element: ExcalidrawElementLike; sig: string } | null {
  if (!raw?.id || !Array.isArray(raw.p)) return null;
  const id = String(raw.id);
  const start = typeof raw.i === "number" && raw.i >= 0 ? Math.floor(raw.i) : 0;
  let buf = buffers.get(cid);
  if (!buf || buf.id !== id) {
    buf = { id, points: [], pressures: [], simulatePressure: true };
    buffers.set(cid, buf);
  }
  const hasPr = Array.isArray(raw.pr) && raw.pr.length * 2 === raw.p.length;
  if (hasPr || raw.sp === 0) buf.simulatePressure = false;
  let count = 0;
  for (let k = 0; k + 1 < raw.p.length; k += 2) {
    const idx = start + count;
    buf.points[idx] = [Number(raw.p[k]), Number(raw.p[k + 1])];
    if (hasPr) {
      buf.pressures[idx] = Number((raw.pr as number[])[count]);
    }
    count += 1;
  }
  const points: number[][] = [];
  const pressures: number[] = [];
  const usePr = !buf.simulatePressure;
  for (let idx = 0; idx < buf.points.length; idx += 1) {
    const pt = buf.points[idx];
    if (!pt) continue;
    points.push(pt);
    if (usePr) pressures.push(buf.pressures[idx] ?? 0.5);
  }
  if (points.length === 0) return null;
  const rawSo = raw.so as { s?: number; v?: string } | undefined;
  const strokeOptions =
    rawSo && typeof rawSo === "object"
      ? {
          ...(typeof rawSo.s === "number" ? { streamline: rawSo.s } : {}),
          ...(typeof rawSo.v === "string" ? { variability: rawSo.v } : {}),
        }
      : undefined;
  const lastPt = points[points.length - 1];
  const sig = `${id}:${points.length}:${lastPt[0]},${lastPt[1]}:${raw.w ?? 0}:${raw.h ?? 0}`;
  const element: ExcalidrawElementLike = {
    id,
    type: "freedraw",
    x: Number(raw.x ?? 0),
    y: Number(raw.y ?? 0),
    width: Math.max(1, Number(raw.w ?? 1)),
    height: Math.max(1, Number(raw.h ?? 1)),
    angle: 0,
    strokeColor: String(raw.c ?? "#1e1e1e"),
    backgroundColor: "transparent",
    fillStyle: "solid",
    strokeWidth: Number(raw.sw ?? 2),
    strokeStyle: typeof raw.ss === "string" ? raw.ss : "solid",
    roughness: 1,
    opacity: typeof raw.op === "number" ? raw.op : 100,
    groupIds: [],
    frameId: null,
    index: "z",
    roundness: null,
    seed: 1,
    // Keep draft version strictly lowest so the committed durable element always wins.
    version: DRAFT_VERSION,
    versionNonce: DRAFT_VERSION_NONCE,
    isDeleted: false,
    boundElements: null,
    updated: Date.now(),
    link: null,
    locked: false,
    points,
    pressures: usePr ? pressures : [],
    simulatePressure: !usePr,
    ...(strokeOptions ? { strokeOptions } : {}),
    lastCommittedPoint: null,
  };
  return { element, sig };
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
  const draftSentAtRef = useRef(0);
  const lastDraftSentIdRef = useRef("");
  const lastDraftSentLenRef = useRef(0);
  const draftBuffersRef = useRef(new Map<number, PeerDraftBuffer>());
  const lastDraftSigRef = useRef(new Map<number, string>());
  const suppressedStrokeIdsRef = useRef<Set<string>>(new Set());
  const hostRef = useRef<HTMLDivElement | null>(null);
  const diskTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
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
  }) => {
    if (!apiRef.current) return;
    const seq = ++remoteApplySeqRef.current;
    applyingRemoteRef.current = true;
    apiRef.current.updateScene({
      ...opts,
      captureUpdate: CaptureUpdateAction.NEVER,
    });
    // Excalidraw/React dispatches onChange asynchronously after updateScene;
    // keep the remote guard active until the latest remote update drains.
    requestAnimationFrame(() => {
      setTimeout(() => {
        if (remoteApplySeqRef.current === seq) {
          applyingRemoteRef.current = false;
        }
      }, 0);
    });
  };

  const applySceneUpdateRemote = (elements: ExcalidrawElementLike[]) => {
    applyRemoteUpdate({ elements });
  };

  const liveNewFreedraw = (
    appState?: Record<string, unknown>
  ): ExcalidrawElementLike | null => {
    const newEl = (apiRef.current?.getAppState?.()?.newElement ?? appState?.newElement) as
      | ExcalidrawElementLike
      | null
      | undefined;
    if (
      newEl?.id &&
      newEl.type === "freedraw" &&
      !suppressedStrokeIdsRef.current.has(newEl.id) &&
      Array.isArray(newEl.points) &&
      newEl.points.length > 0
    ) {
      return newEl;
    }
    return null;
  };

  const findActiveFreedraw = (
    elements?: readonly ExcalidrawElementLike[],
    appState?: Record<string, unknown>
  ): ExcalidrawElementLike | null => {
    const live = liveNewFreedraw(appState);
    if (live) return live;
    if (!pointerDownRef.current) return null;
    const list = elements ?? pendingSceneRef.current?.elements ?? [];
    for (let i = list.length - 1; i >= 0; i -= 1) {
      const el = list[i];
      if (
        !el?.id ||
        el.type !== "freedraw" ||
        suppressedStrokeIdsRef.current.has(el.id) ||
        !Array.isArray(el.points) ||
        el.points.length === 0
      ) {
        continue;
      }
      const verKey = elemKey(el);
      if (lastVersionsRef.current.get(el.id) !== verKey) {
        return el;
      }
    }
    return null;
  };

  const sendActiveDraft = (
    elements?: readonly ExcalidrawElementLike[],
    appState?: Record<string, unknown>
  ) => {
    if (!awarenessRef.current) return;
    const active = findActiveFreedraw(elements, appState);
    if (!active) return;
    const ptLen = Array.isArray(active.points) ? active.points.length : 0;
    // Skip tiny 1-2 point taps so selecting a shape never flashes a dot on peers.
    if (ptLen < 3) return;
    const isNewStroke = active.id !== lastDraftSentIdRef.current;
    const now = Date.now();
    // Flush immediately on a new stroke or when fast movement nears the overlap window.
    if (!isNewStroke && ptLen - lastDraftSentLenRef.current < 6 && now - draftSentAtRef.current < 40) {
      return;
    }
    if (!isNewStroke && ptLen === lastDraftSentLenRef.current) return;
    draftSentAtRef.current = now;
    lastDraftSentIdRef.current = active.id;
    lastDraftSentLenRef.current = ptLen;
    awarenessRef.current.setLocalStateField("draft", buildDraftChunk(active));
  };

  const publishPendingElements = (forceFreedraw = false, ignoreNewElement = false) => {
    const pending = pendingSceneRef.current;
    const elMap = elMapRef.current;
    if (!pending || !elMap) return;

    // Never commit a stroke while Excalidraw still owns it in appState.newElement;
    // stray multi-touch pointerup/pointercancel events must not prematurely lock out drafts.
    const liveNew = ignoreNewElement ? null : liveNewFreedraw(pending.appState);
    const activeDraft =
      liveNew ??
      (!forceFreedraw && pointerDownRef.current
        ? findActiveFreedraw(pending.elements, pending.appState)
        : null);
    if (activeDraft) {
      sendActiveDraft(pending.elements, pending.appState);
    }

    const stillDrawing = Boolean(liveNew) || (!forceFreedraw && pointerDownRef.current);
    const changedEls: Array<{ el: ExcalidrawElementLike; verKey: string }> = [];
    for (const el of pending.elements) {
      if (!el?.id || isDraftElement(el) || suppressedStrokeIdsRef.current.has(el.id)) continue;
      if (
        stillDrawing &&
        ((activeDraft && el.id === activeDraft.id) ||
          (lastDraftSentIdRef.current && el.id === lastDraftSentIdRef.current))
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
    const shouldClearDraft = forceFreedraw && !liveNew;
    if (changedEls.length === 0) {
      if (shouldClearDraft) {
        lastDraftSentIdRef.current = "";
        lastDraftSentLenRef.current = 0;
        awarenessRef.current?.setLocalStateField("draft", null);
      }
      return;
    }

    // Flush pointer batch with the scene update so remote cursor stays locked
    // to the shape being moved or resized (official Excalidraw @next contract).
    batcherRef.current?.flush();

    // Clear ephemeral pen preview once the durable element batch commits.
    if (shouldClearDraft) {
      lastDraftSentIdRef.current = "";
      lastDraftSentLenRef.current = 0;
      awarenessRef.current?.setLocalStateField("draft", null);
    }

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
    dirtyForDiskRef.current = true;
  };

  useEffect(() => {
    const publish = throttleCollabUpdate(() => {
      publishPendingElements();
    });
    throttledPublishRef.current = publish as (() => void) & { cancel?: () => void };

    const batcher = new PointerBatcher((batch) => {
      // Send only the latest position (no stale sample backlog) so slow mobile
      // links skip intermediate frames instead of replaying delayed cursor trails.
      const latest = {
        pointer: batch.pointer,
        button: batch.button,
        withScene: true,
        samples: [],
      };
      awarenessRef.current?.setLocalStateField("pointerBatch", latest);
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
          applyRemoteUpdate({ collaborators });
        }

        const activeDraftIds = new Set<string>();
        for (const [cid, state] of states.entries()) {
          if (cid === localClientId) continue;
          const rawDraft = state?.draft as Record<string, unknown> | null | undefined;
          if (rawDraft?.id && !lastVersionsRef.current.has(String(rawDraft.id))) {
            activeDraftIds.add(String(rawDraft.id));
          }
        }
        let draftSceneUpdated = false;
        for (const [cid, state] of states.entries()) {
          if (cid === localClientId) continue;
          const pb = state?.pointerBatch as {
            pointer?: unknown;
            button?: "up" | "down";
          } | undefined;
          if (pb?.pointer && apiRef.current.updateCollaboratorPointer) {
            // Skip delayed sample replay — snap smoothly to latest known position.
            apiRef.current.updateCollaboratorPointer(String(cid), {
              pointer: pb.pointer,
              button: pb.button ?? "up",
              withScene: true,
              samples: [],
            });
          }
          const rawDraft = state?.draft as Record<string, unknown> | null | undefined;
          const draftId = rawDraft?.id ? String(rawDraft.id) : "";
          if (rawDraft && draftId && !pointerDownRef.current && !lastVersionsRef.current.has(draftId)) {
            const mergedDraft = mergeDraftChunk(draftBuffersRef.current, cid, rawDraft);
            if (mergedDraft && lastDraftSigRef.current.get(cid) !== mergedDraft.sig) {
              lastDraftSigRef.current.set(cid, mergedDraft.sig);
              const localEls = apiRef.current.getSceneElementsIncludingDeleted?.() ?? [];
              let replaced = false;
              const next = localEls
                .filter((el) => !isDraftElement(el) || activeDraftIds.has(el.id))
                .map((el) => {
                  if (el.id === mergedDraft.element.id) {
                    replaced = true;
                    return mergedDraft.element;
                  }
                  return el;
                });
              if (!replaced) next.push(mergedDraft.element);
              draftSceneUpdated = true;
              applySceneUpdateRemote(next);
            }
          } else {
            draftBuffersRef.current.delete(cid);
            lastDraftSigRef.current.delete(cid);
          }
        }
        if (!draftSceneUpdated && !pointerDownRef.current) {
          const localEls = apiRef.current.getSceneElementsIncludingDeleted?.() ?? [];
          const cleaned = localEls.filter(
            (el) => !isDraftElement(el) || activeDraftIds.has(el.id)
          );
          if (cleaned.length !== localEls.length) {
            applySceneUpdateRemote(cleaned);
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
        const deletedIds = new Set<string>();
        for (const el of sortedRemote) {
          if (el?.id && el.isDeleted) deletedIds.add(el.id);
        }
        if (deletedIds.size > 0) {
          for (const [cid, buf] of draftBuffersRef.current.entries()) {
            if (buf?.id && deletedIds.has(buf.id)) {
              draftBuffersRef.current.delete(cid);
              lastDraftSigRef.current.delete(cid);
            }
          }
        }
        const activeDraftIds = new Set<string>();
        for (const buf of draftBuffersRef.current.values()) {
          if (buf?.id && !deletedIds.has(buf.id)) activeDraftIds.add(buf.id);
        }
        const localEls = (apiRef.current.getSceneElementsIncludingDeleted?.() ?? []).filter(
          (el) =>
            !suppressedStrokeIdsRef.current.has(el.id) &&
            (!isDraftElement(el) ||
              (pointerDownRef.current && !deletedIds.has(el.id)) ||
              activeDraftIds.has(el.id))
        );
        const localAppState = apiRef.current.getAppState?.() ?? {};
        const merged = reconcileElements(
          localEls as never,
          sortedRemote as never,
          localAppState as never
        ) as unknown as ExcalidrawElementLike[];

        let changed = false;
        for (const el of sortedRemote) {
          if (!el?.id || isDraftElement(el)) continue;
          const k = elemKey(el);
          if (lastVersionsRef.current.get(el.id) !== k) {
            lastVersionsRef.current.set(el.id, k);
            changed = true;
          }
        }
        if (!changed) return;

        dirtyForDiskRef.current = true;
        applySceneUpdateRemote(merged);
        scheduleDiskFlush(800);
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
      if (prefsTimerRef.current) clearTimeout(prefsTimerRef.current);
      publishPendingElements(true, true);
      const pending = pendingSceneRef.current;
      const durablePending = pending
        ? pending.elements.filter(
            (el) => !isDraftElement(el) && !suppressedStrokeIdsRef.current.has(el.id)
          )
        : [];
      if (
        pending &&
        dirtyForDiskRef.current &&
        sceneVersionSig(durablePending) !== lastSerializedVersionRef.current
      ) {
        const flushed = serializeScene({
          type: "excalidraw",
          version: 2,
          source: "riddlenote-excalidraw",
          elements: durablePending,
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
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    diskTimerRef.current = setTimeout(() => {
      if (pointerDownRef.current || !dirtyForDiskRef.current) {
        return;
      }
      const rawEls = apiRef.current?.getSceneElementsIncludingDeleted?.() ?? pendingSceneRef.current?.elements ?? [];
      const els = rawEls.filter(
        (el) => !isDraftElement(el) && !suppressedStrokeIdsRef.current.has(el.id)
      );
      const appState = apiRef.current?.getAppState?.() ?? pendingSceneRef.current?.appState ?? {};
      const files = pendingSceneRef.current?.files ?? initialScene.current.files;
      const versionSig = sceneVersionSig(els);
      if (versionSig === lastSerializedVersionRef.current) {
        dirtyForDiskRef.current = false;
        return;
      }
      lastSerializedVersionRef.current = versionSig;
      dirtyForDiskRef.current = false;
      const nextSerialized = serializeScene({
        type: "excalidraw",
        version: 2,
        source: "riddlenote-excalidraw",
        elements: els,
        appState,
        files,
      });
      if (nextSerialized === lastSerializedRef.current) return;
      lastSerializedRef.current = nextSerialized;
      // Persist to disk just like Markdown notes (~1s after changes settle).
      ctx.onChange(nextSerialized);
      ctx.onSave();
    }, delayMs);
  };

  const handleChange = (
    elements: readonly ExcalidrawElementLike[],
    appState: Record<string, unknown>,
    files: Record<string, unknown>
  ) => {
    syncBgPatternTransform(appState);
    if (applyingRemoteRef.current) return;
    pendingSceneRef.current = { elements, appState, files };
    if (hasUserInteractedRef.current) {
      dirtyForDiskRef.current = true;
    }

    const sel = (appState.selectedElementIds ?? {}) as Record<string, true>;
    if (toldSelectionRef.current.shouldTell(sel as never)) {
      awarenessRef.current?.setLocalStateField("selection", sel);
    }

    if (pointerDownRef.current || liveNewFreedraw(appState)) {
      sendActiveDraft(elements, appState);
    }
    const nextPrefs = pickExcalidrawPrefs(appState);
    const nextPrefsJson = JSON.stringify(nextPrefs);
    if (nextPrefsJson !== lastPrefsJsonRef.current) {
      lastPrefsJsonRef.current = nextPrefsJson;
      if (prefsTimerRef.current) clearTimeout(prefsTimerRef.current);
      prefsTimerRef.current = setTimeout(() => {
        try {
          const raw = localStorage.getItem(EXCALIDRAW_PREFS_KEY);
          const cur = raw ? (JSON.parse(raw) as Record<string, unknown>) : {};
          localStorage.setItem(EXCALIDRAW_PREFS_KEY, JSON.stringify({ ...cur, ...nextPrefs }));
        } catch {
          // ignore storage errors
        }
      }, 200);
    }
    throttledPublishRef.current?.();
    if (!pointerDownRef.current && hasUserInteractedRef.current) {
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
      onTapDotsRemoved: (removedIds) => {
        for (const id of removedIds) suppressedStrokeIdsRef.current.add(id);
        lastDraftSentIdRef.current = "";
        lastDraftSentLenRef.current = 0;
        awarenessRef.current?.setLocalStateField("draft", null);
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
      },
      onShapePreviewStart: (oldId) => {
        suppressedStrokeIdsRef.current.add(oldId);
        lastDraftSentIdRef.current = "";
        lastDraftSentLenRef.current = 0;
        awarenessRef.current?.setLocalStateField("draft", null);
      },
      onShapeConverted: (oldId, shape, oldElement) => {
        suppressedStrokeIdsRef.current.add(oldId);
        lastDraftSentIdRef.current = "";
        lastDraftSentLenRef.current = 0;
        awarenessRef.current?.setLocalStateField("draft", null);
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
        dirtyForDiskRef.current = true;
        scheduleDiskFlush(800);
      },
    });

    const onPointerDownCapture = () => {
      hasUserInteractedRef.current = true;
      pointerDownRef.current = true;
      lastDraftSentIdRef.current = "";
      lastDraftSentLenRef.current = 0;
      draftSentAtRef.current = 0;
      if (diskTimerRef.current) {
        clearTimeout(diskTimerRef.current);
        diskTimerRef.current = null;
      }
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
      // Wait one tick after Excalidraw's own pointerup handler so the final
      // committed stroke (all points + final version) is captured and sent.
      setTimeout(() => {
        if (!pointerDownRef.current && !liveNewFreedraw()) {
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
          scheduleDiskFlush(1000);
        }
      }, 25);
    };

    el.addEventListener("pointerdown", onPointerDownCapture, { capture: true, passive: true });
    el.addEventListener("pointerup", onPointerEndCapture, { capture: true, passive: true });
    el.addEventListener("pointercancel", onPointerEndCapture, { capture: true, passive: true });
    el.addEventListener("keydown", onKeyDownCapture, { capture: true, passive: true });
    return () => {
      detachGestures();
      el.removeEventListener("pointerdown", onPointerDownCapture, { capture: true });
      el.removeEventListener("pointerup", onPointerEndCapture, { capture: true });
      el.removeEventListener("pointercancel", onPointerEndCapture, { capture: true });
      el.removeEventListener("keydown", onKeyDownCapture, { capture: true });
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
        const wasDown = pointerDownRef.current;
        pointerDownRef.current = payload.button === "down";
        if (payload.button === "down") {
          sendActiveDraft();
        } else if (wasDown && !pointerDownRef.current) {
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
