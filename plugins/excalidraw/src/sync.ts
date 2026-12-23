export interface ExcalidrawElementLike {
  id: string;
  version?: number;
  versionNonce?: number;
  isDeleted?: boolean;
  [key: string]: unknown;
}

export interface ExcalidrawSceneData {
  type: "excalidraw";
  version: number;
  source: string;
  elements: ExcalidrawElementLike[];
  appState: Record<string, unknown>;
  files: Record<string, unknown>;
}

export function createEmptyScene(): ExcalidrawSceneData {
  return {
    type: "excalidraw",
    version: 2,
    source: "riddlenote-excalidraw",
    elements: [],
    appState: {
      viewBackgroundColor: "transparent",
    },
    files: {},
  };
}

export function parseScene(raw: string | undefined | null): ExcalidrawSceneData {
  if (!raw || !raw.trim()) return createEmptyScene();
  try {
    const parsed = JSON.parse(raw) as Partial<ExcalidrawSceneData>;
    return {
      type: "excalidraw",
      version: typeof parsed.version === "number" ? parsed.version : 2,
      source: typeof parsed.source === "string" ? parsed.source : "riddlenote-excalidraw",
      elements: Array.isArray(parsed.elements) ? parsed.elements : [],
      appState: parsed.appState && typeof parsed.appState === "object" ? parsed.appState : {},
      files: parsed.files && typeof parsed.files === "object" ? parsed.files : {},
    };
  } catch {
    return createEmptyScene();
  }
}

export function serializeScene(scene: ExcalidrawSceneData): string {
  const safeAppState: Record<string, unknown> = {};
  if (typeof scene.appState.viewBackgroundColor === "string") {
    safeAppState.viewBackgroundColor = scene.appState.viewBackgroundColor;
  }
  if (typeof scene.appState.gridSize === "number" || scene.appState.gridSize === null) {
    safeAppState.gridSize = scene.appState.gridSize;
  }
  return JSON.stringify(
    {
      type: "excalidraw",
      version: scene.version ?? 2,
      source: "riddlenote-excalidraw",
      elements: scene.elements ?? [],
      appState: safeAppState,
      files: scene.files ?? {},
    },
    null,
    2
  );
}

/**
 * Deterministic element-level merge matching Excalidraw's `reconcileElements`
 * semantics (higher `version` wins, then higher `versionNonce` breaks ties).
 * Safe for isolated offline edits across devices — never produces corrupt JSON.
 */
export function mergeExcalidrawElements(
  localElements: ExcalidrawElementLike[],
  remoteElements: ExcalidrawElementLike[]
): ExcalidrawElementLike[] {
  const byId = new Map<string, ExcalidrawElementLike>();
  const order: string[] = [];

  for (const el of localElements) {
    if (!el?.id) continue;
    byId.set(el.id, el);
    order.push(el.id);
  }

  for (const remote of remoteElements) {
    if (!remote?.id) continue;
    const local = byId.get(remote.id);
    if (!local) {
      byId.set(remote.id, remote);
      order.push(remote.id);
      continue;
    }
    const lv = typeof local.version === "number" ? local.version : 0;
    const rv = typeof remote.version === "number" ? remote.version : 0;
    if (rv > lv) {
      byId.set(remote.id, remote);
    } else if (rv === lv) {
      const ln = typeof local.versionNonce === "number" ? local.versionNonce : 0;
      const rn = typeof remote.versionNonce === "number" ? remote.versionNonce : 0;
      if (rn > ln) byId.set(remote.id, remote);
    }
  }

  return order.map((id) => byId.get(id)!).filter(Boolean);
}

export function mergeExcalidrawScenes(
  localRaw: string,
  remoteRaw: string
): ExcalidrawSceneData {
  const local = parseScene(localRaw);
  const remote = parseScene(remoteRaw);
  return {
    type: "excalidraw",
    version: Math.max(local.version, remote.version),
    source: "riddlenote-excalidraw",
    elements: mergeExcalidrawElements(local.elements, remote.elements),
    appState: { ...remote.appState, ...local.appState },
    files: { ...remote.files, ...local.files },
  };
}
