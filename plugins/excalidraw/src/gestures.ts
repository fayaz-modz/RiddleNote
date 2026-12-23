import { CaptureUpdateAction, viewportCoordsToSceneCoords } from "@excalidraw/excalidraw";
import { convertToShape } from "@excalidraw/element";
import type { ExcalidrawElementLike } from "./sync";

export interface GestureApiLike {
  updateScene: (opts: {
    elements?: ExcalidrawElementLike[];
    appState?: Record<string, unknown>;
    captureUpdate?: unknown;
  }) => void;
  getSceneElementsIncludingDeleted?: () => readonly ExcalidrawElementLike[];
  getAppState?: () => Record<string, unknown>;
  setActiveTool?: (tool: { type: string; locked?: boolean }) => void;
}

export interface GestureHandlers {
  hostEl: HTMLElement;
  draftVersion?: number;
  draftVersionNonce?: number;
  getApi: () => GestureApiLike | null;
  getLiveNewFreedraw: () => ExcalidrawElementLike | null;
  onShapePreviewStart?: (oldId: string) => void;
  onShapeConverted: (
    oldId: string,
    shape: ExcalidrawElementLike,
    oldElement?: ExcalidrawElementLike
  ) => void;
  onTapDotsRemoved?: (removedIds: string[]) => void;
  onMultiTouchStart?: (removedIds: string[]) => void;
  onMultiTouchEnd?: () => void;
}

const UI_EXCLUDE_SELECTOR =
  "button, input, textarea, select, [role='dialog'], .island, .App-toolbar, .exc-toolbar, .App-menu, .Modal";

const QUICK_TAP_MAX_MS = 220;
const QUICK_TAP_MAX_MOVE_PX = 12;
const MULTI_TAP_MAX_MS = 320;
const MULTI_TAP_MAX_MOVE_PX = 24;
const HOLD_DETECT_MS = 450;
const HOLD_MOVE_THRESHOLD_PX = 8;

type ResizeState =
  | {
      kind: "box";
      oldId: string;
      oldElement: ExcalidrawElementLike;
      shape: ExcalidrawElementLike;
      centerX: number;
      centerY: number;
      startDist: number;
      baseW: number;
      baseH: number;
      latestShape: ExcalidrawElementLike;
    }
  | {
      kind: "linear";
      oldId: string;
      oldElement: ExcalidrawElementLike;
      shape: ExcalidrawElementLike;
      latestShape: ExcalidrawElementLike;
    };

function isUiTarget(target: EventTarget | null): boolean {
  return target instanceof Element && Boolean(target.closest(UI_EXCLUDE_SELECTOR));
}

function vibrate(ms: number) {
  try {
    navigator.vibrate?.(ms);
  } catch {
    // Ignore unsupported vibration API
  }
}

function triggerUndo(hostEl: HTMLElement) {
  const btn = hostEl.querySelector<HTMLButtonElement>('[data-testid="button-undo"]');
  if (btn) {
    if (!btn.disabled) btn.click();
    return;
  }
  const target = hostEl.querySelector<HTMLElement>(".excalidraw") ?? hostEl;
  const isMac = /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent);
  target.dispatchEvent(
    new KeyboardEvent("keydown", {
      key: "z",
      code: "KeyZ",
      ctrlKey: !isMac,
      metaKey: isMac,
      bubbles: true,
      cancelable: true,
    })
  );
}

function readActiveTool(api: GestureApiLike): { type: string; locked?: boolean } {
  const t = api.getAppState?.()?.activeTool as { type?: string; locked?: boolean } | undefined;
  return { type: t?.type ?? "freedraw", locked: t?.locked };
}

function toSceneCoords(
  clientX: number,
  clientY: number,
  appState: Record<string, unknown>
): { x: number; y: number } {
  try {
    return viewportCoordsToSceneCoords({ clientX, clientY }, appState as never);
  } catch {
    return { x: clientX, y: clientY };
  }
}

function pointToSegmentDist(
  px: number,
  py: number,
  ax: number,
  ay: number,
  bx: number,
  by: number
): number {
  const dx = bx - ax;
  const dy = by - ay;
  const lenSq = dx * dx + dy * dy;
  if (lenSq === 0) return Math.hypot(px - ax, py - ay);
  const t = Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / lenSq));
  return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}

function hitTestElement(
  el: ExcalidrawElementLike,
  sx: number,
  sy: number,
  tolerance: number
): boolean {
  if (el.isDeleted || el.locked) return false;
  const x = Number(el.x ?? 0);
  const y = Number(el.y ?? 0);
  const w = Number(el.width ?? 0);
  const h = Number(el.height ?? 0);
  const angle = Number(el.angle ?? 0);

  // Transform tap into element's unrotated local frame.
  const cx = x + w / 2;
  const cy = y + h / 2;
  const cos = Math.cos(-angle);
  const sin = Math.sin(-angle);
  const lx = cx + (sx - cx) * cos - (sy - cy) * sin;
  const ly = cy + (sx - cx) * sin + (sy - cy) * cos;

  if (
    (el.type === "line" || el.type === "arrow" || el.type === "freedraw") &&
    Array.isArray(el.points) &&
    el.points.length >= 2
  ) {
    const pts = el.points as number[][];
    const strokePad = Math.max(tolerance, Number(el.strokeWidth ?? 2) * 1.5);
    for (let i = 0; i < pts.length - 1; i += 1) {
      const a = pts[i];
      const b = pts[i + 1];
      if (!Array.isArray(a) || !Array.isArray(b)) continue;
      if (pointToSegmentDist(lx, ly, x + a[0], y + a[1], x + b[0], y + b[1]) <= strokePad) {
        return true;
      }
    }
    return false;
  }

  const minX = Math.min(x, x + w) - tolerance;
  const maxX = Math.max(x, x + w) + tolerance;
  const minY = Math.min(y, y + h) - tolerance;
  const maxY = Math.max(y, y + h) + tolerance;
  if (lx < minX || lx > maxX || ly < minY || ly > maxY) return false;

  if (el.type === "ellipse") {
    const rx = Math.max(1, Math.abs(w) / 2) + tolerance;
    const ry = Math.max(1, Math.abs(h) / 2) + tolerance;
    const nx = (lx - cx) / rx;
    const ny = (ly - cy) / ry;
    return nx * nx + ny * ny <= 1;
  }

  if (el.type === "diamond") {
    const rx = Math.max(1, Math.abs(w) / 2) + tolerance;
    const ry = Math.max(1, Math.abs(h) / 2) + tolerance;
    return Math.abs(lx - cx) / rx + Math.abs(ly - cy) / ry <= 1;
  }

  return true;
}

function findTopmostElementAt(
  elements: readonly ExcalidrawElementLike[],
  beforeIds: Set<string> | null,
  sx: number,
  sy: number,
  tolerance: number
): ExcalidrawElementLike | null {
  for (let i = elements.length - 1; i >= 0; i -= 1) {
    const el = elements[i];
    if (!el?.id || el.isDeleted || el.locked) continue;
    // Skip tiny freedraw dots created by the current tap itself.
    if (
      beforeIds &&
      !beforeIds.has(el.id) &&
      el.type === "freedraw" &&
      Array.isArray(el.points) &&
      el.points.length <= 4
    ) {
      continue;
    }
    if (hitTestElement(el, sx, sy, tolerance)) {
      return el;
    }
  }
  return null;
}

export function attachExcalidrawGestures({
  hostEl,
  draftVersion = 0,
  draftVersionNonce = 2147483647,
  getApi,
  getLiveNewFreedraw,
  onShapePreviewStart,
  onShapeConverted,
  onTapDotsRemoved,
  onMultiTouchStart,
  onMultiTouchEnd,
}: GestureHandlers): () => void {
  const startPoints = new Map<number, { x: number; y: number }>();
  let gestureStartAt = 0;
  let maxTouches = 0;
  let maxMove = 0;
  let ignoreGesture = false;
  let preTouchIds: Set<string> | null = null;

  let primaryDownAt = 0;
  let primaryDownPt: { x: number; y: number } | null = null;
  let primaryMaxMove = 0;
  let primaryBeforeIds: Set<string> | null = null;
  let primaryStartedOnUi = false;
  let primaryMultiTouch = false;

  let prevBeforeEraser: { type: string; locked?: boolean } = { type: "freedraw" };
  let multiTouchActive = false;

  let holdTimer: ReturnType<typeof setTimeout> | null = null;
  let undoTimer: ReturnType<typeof setTimeout> | null = null;
  let holdAnchor: { x: number; y: number } | null = null;
  let activeResize: ResizeState | null = null;
  let resizeRaf: number | null = null;
  let pendingResizePt: { x: number; y: number } | null = null;
  let snappedThisStroke = false;

  const clearHoldTimer = () => {
    if (holdTimer) {
      clearTimeout(holdTimer);
      holdTimer = null;
    }
  };

  const cancelResizeRaf = () => {
    if (resizeRaf !== null) {
      cancelAnimationFrame(resizeRaf);
      resizeRaf = null;
    }
    pendingResizePt = null;
  };

  const cleanupStrayDots = (beforeIds: Set<string> | null): string[] => {
    const api = getApi();
    if (!api || !beforeIds) return [];
    if (readActiveTool(api).type !== "freedraw") return [];
    const current = api.getSceneElementsIncludingDeleted?.() ?? [];
    const removedIds: string[] = [];
    const next = current.filter((item) => {
      const isStray =
        !item.isDeleted &&
        !beforeIds.has(item.id) &&
        item.type === "freedraw" &&
        Array.isArray(item.points) &&
        item.points.length < 10;
      if (isStray) removedIds.push(item.id);
      return !isStray;
    });
    const newEl = api.getAppState?.()?.newElement as ExcalidrawElementLike | null | undefined;
    const clearNewEl = Boolean(
      newEl &&
        newEl.type === "freedraw" &&
        !beforeIds.has(newEl.id) &&
        Array.isArray(newEl.points) &&
        newEl.points.length < 10
    );
    if (removedIds.length > 0 || clearNewEl) {
      if (clearNewEl && newEl?.id && !removedIds.includes(newEl.id)) {
        removedIds.push(newEl.id);
      }
      api.updateScene({
        elements: next,
        ...(clearNewEl ? { appState: { newElement: null } } : {}),
        captureUpdate: CaptureUpdateAction.NEVER,
      });
    }
    return removedIds;
  };

  const tryQuickTapSelect = (clientX: number, clientY: number, beforeIds: Set<string> | null) => {
    const api = getApi();
    if (!api || readActiveTool(api).type !== "freedraw") return;
    const appState = api.getAppState?.() ?? {};
    const zoom = Number((appState.zoom as { value?: number } | undefined)?.value ?? 1) || 1;
    const tolerance = 12 / zoom;
    const scenePt = toSceneCoords(clientX, clientY, appState);
    const elements = api.getSceneElementsIncludingDeleted?.() ?? [];
    const hit = findTopmostElementAt(elements, beforeIds, scenePt.x, scenePt.y, tolerance);
    if (!hit) return;

    const removedIds: string[] = [];
    const next = elements.filter((item) => {
      const isDot =
        Boolean(beforeIds) &&
        !beforeIds!.has(item.id) &&
        item.type === "freedraw" &&
        Array.isArray(item.points) &&
        item.points.length <= 4;
      if (isDot) removedIds.push(item.id);
      return !isDot;
    });
    api.updateScene({
      elements: next,
      appState: {
        newElement: null,
        selectedElementIds: { [hit.id]: true },
      },
      captureUpdate: CaptureUpdateAction.NEVER,
    });
    api.setActiveTool?.({ type: "selection" });
    if (removedIds.length > 0) onTapDotsRemoved?.(removedIds);
    vibrate(8);
  };

  const toggleEraser = (api: GestureApiLike) => {
    const current = readActiveTool(api);
    if (current.type === "eraser") {
      const back = prevBeforeEraser;
      api.setActiveTool?.({
        type: back.type === "eraser" ? "freedraw" : back.type,
        locked: back.locked,
      });
    } else {
      prevBeforeEraser = current;
      api.setActiveTool?.({ type: "eraser" });
    }
  };

  const tryDetectAndConvertShape = () => {
    if (snappedThisStroke || activeResize) return;
    const api = getApi();
    if (!api) return;
    const newEl = getLiveNewFreedraw();
    if (!newEl || !Array.isArray(newEl.points) || newEl.points.length < 6) return;
    const appState = api.getAppState?.() ?? {};
    const elements = api.getSceneElementsIncludingDeleted?.() ?? [];
    const elementsMap = new Map(elements.map((item) => [item.id, item]));
    const frames = elements.filter(
      (item) => !item.isDeleted && (item.type === "frame" || item.type === "magicframe")
    );
    const originX = Number(newEl.x ?? 0);
    const originY = Number(newEl.y ?? 0);
    const globalPoints = (newEl.points as number[][])
      .filter((p) => Array.isArray(p) && p.length >= 2)
      .map((p) => [originX + p[0], originY + p[1]]);
    if (globalPoints.length < 6) return;

    const converted = convertToShape(
      globalPoints as never,
      appState as never,
      elementsMap as never,
      null,
      frames as never
    ) as unknown as ExcalidrawElementLike | undefined;
    if (!converted?.id) return;

    snappedThisStroke = true;
    const remaining = elements.filter((item) => item.id !== newEl.id);
    // Keep preview stamped with draftVersion/Nonce so durable Yjs sync & disk
    // flushes ignore every intermediate resize frame until pointerup commits once.
    const initialShape: ExcalidrawElementLike = {
      ...converted,
      index: (newEl.index ?? converted.index ?? "a0") as string,
      isDeleted: false,
      version: draftVersion,
      versionNonce: draftVersionNonce,
    };

    const isLinear = initialShape.type === "line" || initialShape.type === "arrow";
    if (isLinear && Array.isArray(initialShape.points) && initialShape.points.length >= 2) {
      activeResize = {
        kind: "linear",
        oldId: newEl.id,
        oldElement: newEl,
        shape: initialShape,
        latestShape: initialShape,
      };
    } else {
      const baseW = Math.max(8, Number(initialShape.width ?? 16));
      const baseH = Math.max(8, Number(initialShape.height ?? 16));
      const centerX = Number(initialShape.x ?? 0) + baseW / 2;
      const centerY = Number(initialShape.y ?? 0) + baseH / 2;
      const anchorScene = holdAnchor
        ? toSceneCoords(holdAnchor.x, holdAnchor.y, appState)
        : { x: centerX + baseW / 2, y: centerY + baseH / 2 };
      const startDist = Math.max(8, Math.hypot(anchorScene.x - centerX, anchorScene.y - centerY));
      activeResize = {
        kind: "box",
        oldId: newEl.id,
        oldElement: newEl,
        shape: initialShape,
        centerX,
        centerY,
        startDist,
        baseW,
        baseH,
        latestShape: initialShape,
      };
    }

    api.updateScene({
      elements: [...remaining, initialShape],
      appState: { newElement: null },
      captureUpdate: CaptureUpdateAction.NEVER,
    });
    onShapePreviewStart?.(newEl.id);
    vibrate(15);
  };

  const applyLiveResize = (clientX: number, clientY: number) => {
    const rs = activeResize;
    const api = getApi();
    if (!rs || !api) return;
    const appState = api.getAppState?.() ?? {};
    const scenePt = toSceneCoords(clientX, clientY, appState);
    const elements = api.getSceneElementsIncludingDeleted?.() ?? [];
    let updated: ExcalidrawElementLike;

    if (rs.kind === "linear") {
      const originX = Number(rs.shape.x ?? 0);
      const originY = Number(rs.shape.y ?? 0);
      const dx = scenePt.x - originX;
      const dy = scenePt.y - originY;
      const pts = Array.isArray(rs.shape.points) ? (rs.shape.points as number[][]) : [[0, 0], [dx, dy]];
      const nextPts = [...pts.slice(0, -1), [dx, dy]];
      updated = {
        ...rs.shape,
        points: nextPts,
        width: Math.max(1, Math.abs(dx)),
        height: Math.max(1, Math.abs(dy)),
        version: draftVersion,
        versionNonce: draftVersionNonce,
      };
    } else {
      const dist = Math.max(6, Math.hypot(scenePt.x - rs.centerX, scenePt.y - rs.centerY));
      const scale = Math.max(0.15, Math.min(20, dist / rs.startDist));
      const w = Math.max(8, rs.baseW * scale);
      const h = Math.max(8, rs.baseH * scale);
      updated = {
        ...rs.shape,
        x: rs.centerX - w / 2,
        y: rs.centerY - h / 2,
        width: w,
        height: h,
        version: draftVersion,
        versionNonce: draftVersionNonce,
      };
    }

    rs.latestShape = updated;
    const nextElements = elements.map((el) => (el.id === rs.latestShape.id ? updated : el));
    if (!nextElements.some((el) => el.id === updated.id)) {
      nextElements.push(updated);
    }
    api.updateScene({
      elements: nextElements,
      captureUpdate: CaptureUpdateAction.NEVER,
    });
  };

  const scheduleLiveResize = (clientX: number, clientY: number) => {
    pendingResizePt = { x: clientX, y: clientY };
    if (resizeRaf !== null) return;
    resizeRaf = requestAnimationFrame(() => {
      resizeRaf = null;
      const pt = pendingResizePt;
      pendingResizePt = null;
      if (pt && activeResize) applyLiveResize(pt.x, pt.y);
    });
  };

  const commitActiveResize = () => {
    cancelResizeRaf();
    const rs = activeResize;
    if (!rs) return;
    activeResize = null;
    const api = getApi();
    if (!api) return;
    const elements = api.getSceneElementsIncludingDeleted?.() ?? [];
    const finalShape: ExcalidrawElementLike = {
      ...rs.latestShape,
      isDeleted: false,
      version: Math.max(1, Number(rs.shape.version ?? 0) + 1),
      versionNonce: Math.floor(Math.random() * 2_000_000_000),
    };
    const nextElements = elements
      .filter((el) => el.id !== rs.oldId)
      .map((el) => (el.id === finalShape.id ? finalShape : el));
    if (!nextElements.some((el) => el.id === finalShape.id)) {
      nextElements.push(finalShape);
    }
    api.updateScene({
      elements: nextElements,
      appState: {
        newElement: null,
        selectedElementIds: { [finalShape.id]: true },
      },
      captureUpdate: CaptureUpdateAction.IMMEDIATELY,
    });
    api.setActiveTool?.({ type: "selection" });
    const committed =
      api.getSceneElementsIncludingDeleted?.().find((el) => el.id === finalShape.id) ?? finalShape;
    onShapeConverted(rs.oldId, committed, rs.oldElement);
  };

  const scheduleHoldDetect = (x: number, y: number) => {
    if (snappedThisStroke || activeResize) return;
    const api = getApi();
    if (!api || readActiveTool(api).type !== "freedraw") {
      clearHoldTimer();
      return;
    }
    if (
      holdAnchor &&
      Math.hypot(x - holdAnchor.x, y - holdAnchor.y) <= HOLD_MOVE_THRESHOLD_PX &&
      holdTimer
    ) {
      return;
    }
    holdAnchor = { x, y };
    clearHoldTimer();
    holdTimer = setTimeout(() => {
      holdTimer = null;
      tryDetectAndConvertShape();
    }, HOLD_DETECT_MS);
  };

  const onTouchStart = (e: TouchEvent) => {
    if (isUiTarget(e.target)) {
      ignoreGesture = true;
      return;
    }
    if (startPoints.size === 0) {
      gestureStartAt = Date.now();
      maxTouches = 0;
      maxMove = 0;
      ignoreGesture = false;
      const current = getApi()?.getSceneElementsIncludingDeleted?.() ?? [];
      preTouchIds = new Set(current.map((item) => item.id));
    }
    for (let i = 0; i < e.changedTouches.length; i += 1) {
      const t = e.changedTouches[i];
      startPoints.set(t.identifier, { x: t.clientX, y: t.clientY });
    }
    maxTouches = Math.max(maxTouches, e.touches.length);
    if (e.touches.length >= 2) {
      primaryMultiTouch = true;
      clearHoldTimer();
      const wasActive = multiTouchActive;
      multiTouchActive = true;
      const removedIds = !activeResize ? cleanupStrayDots(preTouchIds) : [];
      if (!activeResize) preTouchIds = null;
      if (!wasActive || removedIds.length > 0) {
        onMultiTouchStart?.(removedIds);
      }
    }
  };

  const onTouchMove = (e: TouchEvent) => {
    if (ignoreGesture) return;
    for (let i = 0; i < e.changedTouches.length; i += 1) {
      const t = e.changedTouches[i];
      const start = startPoints.get(t.identifier);
      if (!start) continue;
      const d = Math.hypot(t.clientX - start.x, t.clientY - start.y);
      if (d > maxMove) maxMove = d;
    }
  };

  const onTouchEnd = (e: TouchEvent) => {
    const now = Date.now();
    for (let i = 0; i < e.changedTouches.length; i += 1) {
      startPoints.delete(e.changedTouches[i].identifier);
    }
    if (e.touches.length > 0) return;

    const wasMultiTouch = multiTouchActive;
    multiTouchActive = false;
    const duration = now - gestureStartAt;
    const touches = maxTouches;
    const moved = maxMove;
    const ignored = ignoreGesture;
    preTouchIds = null;
    startPoints.clear();
    maxTouches = 0;
    maxMove = 0;
    ignoreGesture = false;
    if (wasMultiTouch) {
      onMultiTouchEnd?.();
    }
    if (ignored || activeResize || snappedThisStroke) return;

    const api = getApi();
    if (!api) return;

    if (touches === 3 && duration < MULTI_TAP_MAX_MS && moved < MULTI_TAP_MAX_MOVE_PX) {
      toggleEraser(api);
      vibrate(12);
      return;
    }

    if (touches === 2 && duration < MULTI_TAP_MAX_MS && moved < MULTI_TAP_MAX_MOVE_PX) {
      // Wait for Excalidraw's own touchend/pointerup handlers to clear in-flight
      // state (`newElement`, `selectionElement`, `selectedElementsAreBeingDragged`),
      // otherwise `executeHistoryAction` silently skips `history.undo()`.
      if (undoTimer) clearTimeout(undoTimer);
      undoTimer = setTimeout(() => {
        undoTimer = null;
        triggerUndo(hostEl);
      }, 40);
      vibrate(10);
    }
  };

  const onPointerDown = (e: PointerEvent) => {
    snappedThisStroke = false;
    activeResize = null;
    holdAnchor = null;
    clearHoldTimer();
    if (!e.isPrimary) {
      primaryMultiTouch = true;
      return;
    }
    primaryStartedOnUi = isUiTarget(e.target);
    primaryMultiTouch = false;
    primaryDownAt = Date.now();
    primaryDownPt = { x: e.clientX, y: e.clientY };
    primaryMaxMove = 0;
    const current = getApi()?.getSceneElementsIncludingDeleted?.() ?? [];
    primaryBeforeIds = new Set(current.map((item) => item.id));
    if (!primaryStartedOnUi) {
      scheduleHoldDetect(e.clientX, e.clientY);
    }
  };

  const onPointerMove = (e: PointerEvent) => {
    if (!e.isPrimary) return;
    if (primaryDownPt) {
      const d = Math.hypot(e.clientX - primaryDownPt.x, e.clientY - primaryDownPt.y);
      if (d > primaryMaxMove) primaryMaxMove = d;
    }
    if (activeResize) {
      e.preventDefault();
      e.stopPropagation();
      scheduleLiveResize(e.clientX, e.clientY);
      return;
    }
    if (e.buttons === 0 && e.pointerType === "mouse") return;
    scheduleHoldDetect(e.clientX, e.clientY);
  };

  const onPointerEnd = (e: PointerEvent) => {
    clearHoldTimer();
    holdAnchor = null;
    if (activeResize) {
      commitActiveResize();
      snappedThisStroke = false;
      primaryDownPt = null;
      primaryBeforeIds = null;
      return;
    }

    const wasQuickTap =
      e.isPrimary &&
      !primaryStartedOnUi &&
      !primaryMultiTouch &&
      !snappedThisStroke &&
      primaryDownPt !== null &&
      Date.now() - primaryDownAt <= QUICK_TAP_MAX_MS &&
      primaryMaxMove <= QUICK_TAP_MAX_MOVE_PX;
    const tapX = primaryDownPt?.x ?? e.clientX;
    const tapY = primaryDownPt?.y ?? e.clientY;
    const beforeIds = primaryBeforeIds;
    primaryDownPt = null;
    primaryBeforeIds = null;
    snappedThisStroke = false;

    if (wasQuickTap) {
      // Wait one tick so Excalidraw finishes committing the tap dot before we remove it.
      setTimeout(() => {
        tryQuickTapSelect(tapX, tapY, beforeIds);
      }, 20);
    }
  };

  hostEl.addEventListener("touchstart", onTouchStart, { capture: true, passive: true });
  hostEl.addEventListener("touchmove", onTouchMove, { capture: true, passive: true });
  hostEl.addEventListener("touchend", onTouchEnd, { capture: true, passive: true });
  hostEl.addEventListener("touchcancel", onTouchEnd, { capture: true, passive: true });
  hostEl.addEventListener("pointerdown", onPointerDown, { capture: true, passive: true });
  hostEl.addEventListener("pointermove", onPointerMove, { capture: true, passive: false });
  hostEl.addEventListener("pointerup", onPointerEnd, { capture: true, passive: true });
  hostEl.addEventListener("pointercancel", onPointerEnd, { capture: true, passive: true });

  return () => {
    clearHoldTimer();
    if (undoTimer) {
      clearTimeout(undoTimer);
      undoTimer = null;
    }
    cancelResizeRaf();
    activeResize = null;
    hostEl.removeEventListener("touchstart", onTouchStart, { capture: true });
    hostEl.removeEventListener("touchmove", onTouchMove, { capture: true });
    hostEl.removeEventListener("touchend", onTouchEnd, { capture: true });
    hostEl.removeEventListener("touchcancel", onTouchEnd, { capture: true });
    hostEl.removeEventListener("pointerdown", onPointerDown, { capture: true });
    hostEl.removeEventListener("pointermove", onPointerMove, { capture: true });
    hostEl.removeEventListener("pointerup", onPointerEnd, { capture: true });
    hostEl.removeEventListener("pointercancel", onPointerEnd, { capture: true });
  };
}
