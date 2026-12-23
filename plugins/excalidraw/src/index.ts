import { EXCALIDRAW_TAG, defineExcalidrawElement } from "./ExcalidrawElement";
import { renderSceneToSvg } from "./render";
import { createEmptyScene, mergeExcalidrawScenes, serializeScene } from "./sync";
import { readSettings, type PluginContext, type ViewHostContext } from "./types";

function mountSettings(container: HTMLElement, ctx: PluginContext): () => void {
  const wrap = document.createElement("div");
  wrap.style.display = "flex";
  wrap.style.flexDirection = "column";
  wrap.style.gap = "0.75rem";
  wrap.style.width = "100%";
  wrap.style.color = "var(--ui-foreground)";

  const gridRow = makeToggleRow("Show grid by default", false);
  const zenRow = makeToggleRow("Open in zen mode", false);
  wrap.append(gridRow.el, zenRow.el);
  container.appendChild(wrap);

  void ctx.settings.load().then((raw) => {
    const s = readSettings(raw);
    gridRow.input.checked = s.gridModeEnabled;
    zenRow.input.checked = s.zenModeEnabled;
  });

  const persist = () => {
    void ctx.settings.save({
      gridModeEnabled: gridRow.input.checked,
      zenModeEnabled: zenRow.input.checked,
    });
  };
  gridRow.input.addEventListener("change", persist);
  zenRow.input.addEventListener("change", persist);

  return () => {
    gridRow.input.removeEventListener("change", persist);
    zenRow.input.removeEventListener("change", persist);
    wrap.remove();
  };
}

function makeToggleRow(label: string, checked: boolean) {
  const el = document.createElement("label");
  el.style.display = "flex";
  el.style.alignItems = "center";
  el.style.justifyContent = "space-between";
  el.style.gap = "1rem";
  el.style.cursor = "pointer";
  const span = document.createElement("span");
  span.textContent = label;
  const input = document.createElement("input");
  input.type = "checkbox";
  input.checked = checked;
  el.append(span, input);
  return { el, input };
}

function mountGalleryView(container: HTMLElement, ctx: ViewHostContext): () => void {
  const root = document.createElement("div");
  root.style.padding = "1.5rem";
  root.style.color = "var(--ui-foreground)";
  const h = document.createElement("h2");
  h.textContent = "Excalidraw Drawings";
  h.style.margin = "0 0 0.5rem 0";
  const p = document.createElement("p");
  p.textContent =
    "Use the file explorer New > Drawing menu or open any .excalidraw file to start editing with live CRDT sync.";
  p.style.color = "var(--ui-muted-foreground)";
  root.append(h, p);
  container.appendChild(root);
  return () => root.remove();
}

const pluginModule = {
  editorWebComponent: EXCALIDRAW_TAG,

  activate() {
    defineExcalidrawElement();
  },

  createEmptyContent() {
    return serializeScene(createEmptyScene());
  },

  renderEmbed(ctx: { rawText?: string; theme: "light" | "dark" }) {
    return renderSceneToSvg(ctx.rawText ?? "", ctx.theme);
  },

  renderCodeBlock(ctx: { rawBody: string; theme: "light" | "dark" }) {
    return renderSceneToSvg(ctx.rawBody, ctx.theme);
  },

  mountSettings,
  mountView: mountGalleryView,

  async onConflict(localBytes: Uint8Array, remoteBytes: Uint8Array) {
    const dec = new TextDecoder();
    const enc = new TextEncoder();
    const merged = mergeExcalidrawScenes(dec.decode(localBytes), dec.decode(remoteBytes));
    return {
      action: "merged" as const,
      bytes: enc.encode(serializeScene(merged)),
    };
  },

  onCommand(commandId: string, ctx: PluginContext) {
    if (commandId === "new-drawing") {
      ctx.notify.info("Right-click a folder or empty area in the explorer → New → Drawing.");
    }
  },
};

export default pluginModule;
