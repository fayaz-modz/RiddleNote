import type { ExcalidrawElementLike } from "./sync";

export const DRAFT_WINDOW = 6;
export const DRAFT_VERSION = 0;
export const DRAFT_VERSION_NONCE = 2147483647;
export const PREVIEW_MAX_ELEMENTS = 6;
export const PREVIEW_INTERVAL_MS = 33;

export const LIVE_DRAFT_SHAPE_TYPES = new Set([
  "rectangle",
  "ellipse",
  "diamond",
  "line",
  "arrow",
]);

export interface PeerDraftBuffer {
  id: string;
  points: Array<number[] | undefined>;
  pressures: Array<number | undefined>;
  simulatePressure: boolean;
}

export type PreviewPatch =
  | { g: [number, number]; k?: string[] }
  | { t: Array<Array<number | string | number[]>> };

export type DecodedPreview =
  | { kind: "delta"; dx: number; dy: number; ids: Set<string> | null }
  | { kind: "items"; byId: Map<string, Array<number | string | number[]>> };

export function isDraftElement(el: ExcalidrawElementLike | null | undefined): boolean {
  return Boolean(el && el.version === DRAFT_VERSION && el.versionNonce === DRAFT_VERSION_NONCE);
}

export function round1(v: unknown): number {
  return Math.round((typeof v === "number" && Number.isFinite(v) ? v : 0) * 10) / 10;
}

export function buildDraftChunk(el: ExcalidrawElementLike): Record<string, unknown> {
  const rawPts = Array.isArray(el.points) ? (el.points as number[][]) : [];
  const rawPr = Array.isArray(el.pressures) ? (el.pressures as number[]) : [];
  const start = Math.max(0, rawPts.length - DRAFT_WINDOW);
  const flatPts: number[] = [];
  const pressures: number[] = [];
  const hasRealPressure = el.simulatePressure === false && rawPr.length > 0;
  for (let i = start; i < rawPts.length; i += 1) {
    const p = rawPts[i];
    if (!Array.isArray(p) || p.length < 2) continue;
    flatPts.push(round1(p[0]), round1(p[1]));
    if (hasRealPressure) {
      pressures.push(Math.round((rawPr[i] ?? 0.5) * 100) / 100);
    }
  }
  const chunk: Record<string, unknown> = {
    id: el.id,
    x: round1(el.x),
    y: round1(el.y),
    w: round1(el.width),
    h: round1(el.height),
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

export function buildShapeDraft(el: ExcalidrawElementLike): Record<string, unknown> | null {
  const type = typeof el.type === "string" ? el.type : "";
  if (!el.id || !LIVE_DRAFT_SHAPE_TYPES.has(type)) return null;
  const isLinear = type === "line" || type === "arrow";
  const w = round1(el.width);
  const h = round1(el.height);
  const chunk: Record<string, unknown> = {
    id: el.id,
    t: type,
    x: round1(el.x),
    y: round1(el.y),
    w,
    h,
    c: el.strokeColor ?? "#1e1e1e",
    sw: el.strokeWidth ?? 2,
  };
  if (typeof el.backgroundColor === "string" && el.backgroundColor !== "transparent") {
    chunk.bg = el.backgroundColor;
  }
  if (typeof el.fillStyle === "string" && el.fillStyle !== "solid") chunk.fs = el.fillStyle;
  if (typeof el.strokeStyle === "string" && el.strokeStyle !== "solid") chunk.ss = el.strokeStyle;
  if (typeof el.roughness === "number" && el.roughness !== 1) chunk.rn = el.roughness;
  if (typeof el.opacity === "number" && el.opacity !== 100) chunk.op = el.opacity;
  if (typeof el.angle === "number" && Math.abs(el.angle) > 0.001) {
    chunk.ang = Math.round(el.angle * 1000) / 1000;
  }
  if (typeof el.seed === "number") chunk.sd = el.seed;
  if (el.roundness && typeof el.roundness === "object") chunk.rd = el.roundness;
  if (isLinear) {
    const rawPts = Array.isArray(el.points) ? (el.points as number[][]) : [];
    const flat: number[] = [];
    const limit = Math.min(rawPts.length, 16);
    for (let i = 0; i < limit; i += 1) {
      const p = rawPts[i];
      if (!Array.isArray(p) || p.length < 2) continue;
      flat.push(round1(p[0]), round1(p[1]));
    }
    if (flat.length < 4) return null;
    chunk.p = flat;
    if (type === "arrow") {
      if (el.startArrowhead) chunk.sa = el.startArrowhead;
      if (el.endArrowhead !== undefined && el.endArrowhead !== null) chunk.ea = el.endArrowhead;
      if (el.elbowed) chunk.eb = 1;
    }
  } else if (Math.abs(w) < 2 && Math.abs(h) < 2) {
    return null;
  }
  return chunk;
}

function sameSizeAndAngle(a: ExcalidrawElementLike, b: ExcalidrawElementLike): boolean {
  return (
    Math.abs(round1(a.width) - round1(b.width)) <= 0.2 &&
    Math.abs(round1(a.height) - round1(b.height)) <= 0.2 &&
    Math.abs(Number(a.angle ?? 0) - Number(b.angle ?? 0)) <= 0.002
  );
}

/**
 * Compact live preview encoder designed to stay well under the ~1.4 KB QUIC
 * datagram MTU:
 * - Rigid group/single move (all changed elements share the same dx/dy): `{ g: [dx, dy] }`
 *   (uses the peer's existing awareness `selection` when all selected IDs match,
 *   otherwise attaches `k: ids` if compact).
 * - Resize / rotate / arrow adjust: `{ t: [[id, x, y, w, h, angle?, flatPts?], ...] }`
 */
export function buildPreviewPatch(
  els: ExcalidrawElementLike[],
  getBase?: (id: string) => ExcalidrawElementLike | undefined,
  selectedIds?: Record<string, true>
): { sig: string; payload: PreviewPatch } | null {
  if (els.length === 0) return null;

  // Detect uniform rigid translation (works for ANY number of selected elements).
  if (getBase) {
    let refDx = 0;
    let refDy = 0;
    let allRigid = true;
    const ids: string[] = [];
    for (let i = 0; i < els.length; i += 1) {
      const el = els[i];
      if (!el?.id || el.isDeleted) continue;
      const base = getBase(el.id);
      if (!base || !sameSizeAndAngle(el, base)) {
        allRigid = false;
        break;
      }
      const dx = round1(Number(el.x ?? 0) - Number(base.x ?? 0));
      const dy = round1(Number(el.y ?? 0) - Number(base.y ?? 0));
      if (ids.length === 0) {
        refDx = dx;
        refDy = dy;
      } else if (Math.abs(dx - refDx) > 0.5 || Math.abs(dy - refDy) > 0.5) {
        allRigid = false;
        break;
      }
      ids.push(el.id);
    }
    if (allRigid && ids.length > 0 && (refDx !== 0 || refDy !== 0)) {
      const selKeys = selectedIds ? Object.keys(selectedIds) : [];
      const matchesSelection =
        selKeys.length === ids.length && ids.every((id) => Boolean(selectedIds?.[id]));
      const payload: PreviewPatch =
        ids.length <= 6
          ? { g: [refDx, refDy], k: ids }
          : matchesSelection || ids.length > 10
            ? { g: [refDx, refDy] }
            : { g: [refDx, refDy], k: ids };
      return {
        sig: `g:${refDx},${refDy}:${matchesSelection ? "sel" : ids.join(",")}`,
        payload,
      };
    }
  }

  // Fallback for resize / rotate / arrow point adjustment.
  if (els.length > PREVIEW_MAX_ELEMENTS) return null;
  const tuples: Array<Array<number | string | number[]>> = [];
  const sigParts: string[] = [];
  for (const el of els) {
    if (!el?.id || el.isDeleted) continue;
    const x = round1(el.x);
    const y = round1(el.y);
    const w = round1(el.width);
    const h = round1(el.height);
    const angle = typeof el.angle === "number" ? Math.round(el.angle * 1000) / 1000 : 0;
    const tuple: Array<number | string | number[]> = [el.id, x, y, w, h];
    let hasPts = false;
    let flat: number[] = [];
    if ((el.type === "arrow" || el.type === "line") && Array.isArray(el.points)) {
      const pts = el.points as number[][];
      if (pts.length <= 16) {
        flat = [];
        for (const p of pts) {
          if (Array.isArray(p) && p.length >= 2) {
            flat.push(round1(p[0]), round1(p[1]));
          }
        }
        hasPts = flat.length >= 4;
      }
    }
    if (angle !== 0 || hasPts) tuple.push(angle);
    if (hasPts) tuple.push(flat);
    tuples.push(tuple);
    sigParts.push(`${el.id}:${x},${y},${w},${h}:${angle}:${hasPts ? flat.join(",") : ""}`);
  }
  if (tuples.length === 0) return null;
  return { sig: `t:${sigParts.join("|")}`, payload: { t: tuples } };
}

export function decodePreviewPatch(
  raw: unknown,
  peerSelection?: Record<string, true>
): DecodedPreview | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as {
    g?: unknown;
    k?: unknown;
    t?: unknown;
    e?: unknown;
  };
  if (Array.isArray(obj.g) && obj.g.length === 2) {
    const dx = Number(obj.g[0]);
    const dy = Number(obj.g[1]);
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) return null;
    if (Array.isArray(obj.k) && obj.k.length > 0) {
      return { kind: "delta", dx, dy, ids: new Set(obj.k.map(String)) };
    }
    if (peerSelection) {
      const selIds = Object.keys(peerSelection);
      if (selIds.length > 0) return { kind: "delta", dx, dy, ids: new Set(selIds) };
    }
    return null;
  }
  if (Array.isArray(obj.t) && obj.t.length > 0) {
    const byId = new Map<string, Array<number | string | number[]>>();
    for (const tuple of obj.t) {
      if (Array.isArray(tuple) && tuple.length >= 5 && typeof tuple[0] === "string") {
        byId.set(tuple[0], tuple as Array<number | string | number[]>);
      }
    }
    if (byId.size > 0) return { kind: "items", byId };
  }
  // Accept legacy `{ e: [{ id, x, y, w, h, a?, p? }] }` payloads from older peer builds.
  if (Array.isArray(obj.e) && obj.e.length > 0) {
    const byId = new Map<string, Array<number | string | number[]>>();
    for (const item of obj.e) {
      if (!item || typeof item !== "object") continue;
      const rec = item as Record<string, unknown>;
      if (typeof rec.id !== "string") continue;
      const tuple: Array<number | string | number[]> = [
        rec.id,
        round1(rec.x),
        round1(rec.y),
        round1(rec.w),
        round1(rec.h),
      ];
      const angle = typeof rec.a === "number" ? rec.a : 0;
      const hasPts = Array.isArray(rec.p) && rec.p.length >= 4;
      if (angle !== 0 || hasPts) tuple.push(angle);
      if (hasPts) tuple.push(rec.p as number[]);
      byId.set(rec.id, tuple);
    }
    if (byId.size > 0) return { kind: "items", byId };
  }
  return null;
}

export function applyPreviewTupleToElement(
  base: ExcalidrawElementLike,
  tuple: Array<number | string | number[]>
): ExcalidrawElementLike {
  const next: ExcalidrawElementLike = {
    ...base,
    x: typeof tuple[1] === "number" ? tuple[1] : base.x,
    y: typeof tuple[2] === "number" ? tuple[2] : base.y,
    width: typeof tuple[3] === "number" ? tuple[3] : base.width,
    height: typeof tuple[4] === "number" ? tuple[4] : base.height,
    angle: typeof tuple[5] === "number" ? tuple[5] : 0,
    version: DRAFT_VERSION,
    versionNonce: DRAFT_VERSION_NONCE,
    updated: Date.now(),
  };
  if (Array.isArray(tuple[6])) {
    const flat = tuple[6] as number[];
    const pts: number[][] = [];
    for (let i = 0; i + 1 < flat.length; i += 2) {
      pts.push([Number(flat[i]), Number(flat[i + 1])]);
    }
    if (pts.length >= 2) next.points = pts;
  }
  return next;
}

export function applyPreviewDeltaToElement(
  base: ExcalidrawElementLike,
  dx: number,
  dy: number
): ExcalidrawElementLike {
  return {
    ...base,
    x: Number(base.x ?? 0) + dx,
    y: Number(base.y ?? 0) + dy,
    version: DRAFT_VERSION,
    versionNonce: DRAFT_VERSION_NONCE,
    updated: Date.now(),
  };
}

export function mergeDraftChunk(
  buffers: Map<number, PeerDraftBuffer>,
  cid: number,
  raw: Record<string, unknown>
): { element: ExcalidrawElementLike; sig: string } | null {
  if (!raw?.id) return null;
  const id = String(raw.id);
  const rawType = typeof raw.t === "string" ? raw.t : "freedraw";

  if (LIVE_DRAFT_SHAPE_TYPES.has(rawType)) {
    buffers.delete(cid);
    const isLinear = rawType === "line" || rawType === "arrow";
    const x = Number(raw.x ?? 0);
    const y = Number(raw.y ?? 0);
    const w = Number(raw.w ?? 0);
    const h = Number(raw.h ?? 0);
    const base: ExcalidrawElementLike = {
      id,
      type: rawType,
      x,
      y,
      width: isLinear ? w : Math.max(1, Math.abs(w)),
      height: isLinear ? h : Math.max(1, Math.abs(h)),
      angle: typeof raw.ang === "number" ? raw.ang : 0,
      strokeColor: String(raw.c ?? "#1e1e1e"),
      backgroundColor: typeof raw.bg === "string" ? raw.bg : "transparent",
      fillStyle: typeof raw.fs === "string" ? raw.fs : "solid",
      strokeWidth: Number(raw.sw ?? 2),
      strokeStyle: typeof raw.ss === "string" ? raw.ss : "solid",
      roughness: typeof raw.rn === "number" ? raw.rn : 1,
      opacity: typeof raw.op === "number" ? raw.op : 100,
      groupIds: [],
      frameId: null,
      index: "z",
      roundness: raw.rd && typeof raw.rd === "object" ? raw.rd : null,
      seed: typeof raw.sd === "number" ? raw.sd : 1,
      version: DRAFT_VERSION,
      versionNonce: DRAFT_VERSION_NONCE,
      isDeleted: false,
      boundElements: null,
      updated: Date.now(),
      link: null,
      locked: false,
    };
    let sig = `${rawType}:${id}:${x},${y},${w},${h}:${base.angle}`;
    if (isLinear) {
      const flat = Array.isArray(raw.p) ? (raw.p as number[]) : [];
      const points: number[][] = [];
      for (let i = 0; i + 1 < flat.length; i += 2) {
        points.push([Number(flat[i]), Number(flat[i + 1])]);
      }
      if (points.length < 2) return null;
      base.points = points;
      base.lastCommittedPoint = null;
      base.startBinding = null;
      base.endBinding = null;
      base.startArrowhead = raw.sa ?? null;
      base.endArrowhead = raw.ea ?? null;
      if (raw.eb === 1) base.elbowed = true;
      sig += `:${flat.join(",")}`;
    }
    return { element: base, sig };
  }

  if (!Array.isArray(raw.p)) return null;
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
