import { pdfRenderPage, readVaultBinaryDataUrl, readVaultFile } from "$lib/api/vault";
import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
import { pluginManager } from "$lib/plugins/manager.svelte";
import { findAnyPluginForExtension } from "$lib/plugins/contributions";
import {
  getCachedRender,
  hashContent,
  setCachedRender,
} from "$lib/plugins/cache";
import {
  attachCodeCopyButtons,
  buildSandboxedHtmlSrcdoc,
  nextIframeId,
  registerIframeContext,
  resolveDomVaultAssets,
  resolveHtmlStringAssets,
  resolveVaultRelPath,
} from "$lib/markdown/htmlUtils";
import { extractNoteFragment, resolveLink } from "$lib/markdown/links";
import { highlightCodeBlocks } from "$lib/markdown/codeHighlight";
import {
  getActiveVaultIndex,
  subscribeVaultContentChanges,
} from "$lib/markdown/vaultIndex.svelte";
import { renderMermaidInto } from "$lib/markdown/mermaidUtils";
import { renderMarkdownToHtml } from "$lib/markdown/renderer";
import { mount, unmount } from "svelte";
import DatabaseGrid from "$lib/components/DatabaseGrid.svelte";
import { dbAbsolutePath, dbCreate } from "$lib/api/database";

/**
 * Shared hydration for `![[...]]` embed placeholders produced by the renderer
 * (`[data-rn-embed]` elements). Used by both the reading preview
 * (MarkdownPreview) and the live editor (EmbedWidget in livePreview.ts), so
 * embedded notes render identically in both, including nested embeds:
 * placeholders inside an embedded note are hydrated recursively, with
 * sibling embeds loading in parallel.
 *
 * Recursion is bounded two ways:
 * - a cycle (a note embedding itself, directly or transitively) is detected
 *   via the ancestor chain and rendered as a notice instead of looping;
 * - MAX_EMBED_DEPTH caps non-cyclic chains.
 * The same note embedded twice as siblings is fine — ancestors are per-chain.
 */
export const MAX_EMBED_DEPTH = 10;

export interface EmbedHydrationOptions {
  vaultPath: string;
  /** Vault-relative path of the note containing the placeholders at this level. */
  relPath: string;
  vaultFiles?: string[];
  allowJs: boolean;
  /** Normalized keys (see embedPathKey) of notes already in this embed chain. */
  ancestors?: string[];
  onMeasure?: () => void;
  onOpenWikilink?: (target: string) => void;
}

export { classifyEmbed } from "./embedKind";

/** Normalized identity key for a vault-relative path, for cycle detection. */
export function embedPathKey(path: string): string {
  const parts: string[] = [];
  for (const seg of path.trim().replace(/\\/g, "/").split("/")) {
    if (!seg || seg === ".") continue;
    if (seg === "..") parts.pop();
    else parts.push(seg);
  }
  return parts.join("/").toLowerCase();
}

/** Bold title shown for an embed: the heading for `[[Note#Heading]]`
 *  section embeds, otherwise the target file's name (without `.md`). */
export function embedTitle(kind: string, rawSrc: string, src: string): string {
  const hashIdx = rawSrc.indexOf("#");
  const frag = hashIdx >= 0 ? rawSrc.slice(hashIdx + 1).trim() : "";
  if (kind === "database") {
    const base = (src.split("#")[0].split("/").pop() ?? src).replace(/\.rdb$/i, "");
    return frag ? `${base} › ${frag}` : base;
  }
  if (kind === "note" && frag && !frag.startsWith("^")) {
    try {
      return decodeURIComponent(frag);
    } catch {
      return frag;
    }
  }
  const base = (src.split("#")[0].split("/").pop() ?? src).trim();
  return kind === "note" ? base.replace(/\.md$/i, "") : base;
}

function embedTitleEl(text: string): HTMLDivElement {
  const div = document.createElement("div");
  div.className = "rn-embed-title";
  div.textContent = text;
  return div;
}

export interface EmbedPostProcessOptions {
  vaultPath: string;
  /** Vault-relative path of the note the HTML belongs to (asset base). */
  relPath: string;
  onMeasure?: () => void;
  onOpenWikilink?: (target: string) => void;
}

/**
 * The post-processing every rendered note goes through, wherever it is
 * shown: code-copy buttons, vault asset resolution, syntax highlighting,
 * and mermaid diagrams. One implementation for the reading preview, the
 * live editor's embeds, and standalone note previews.
 */
export function postProcessRenderedHtml(
  el: HTMLElement,
  opts: EmbedPostProcessOptions
): void {
  attachCodeCopyButtons(el);
  resolveDomVaultAssets(el, opts.vaultPath, opts.relPath, opts.onMeasure);
  void highlightCodeBlocks(el, opts.onMeasure);
  for (const mermaidEl of el.querySelectorAll<HTMLElement>("[data-rn-mermaid]")) {
    const code = mermaidEl.querySelector(".rn-mermaid-src")?.textContent ?? "";
    if (code.trim()) {
      void renderMermaidInto(mermaidEl, code, opts.onOpenWikilink).then(() =>
        opts.onMeasure?.()
      );
    }
  }
}

/* ------------------------------------------------------------------ *
 * Live preview invalidation: an embedded note must re-render when its
 * target is edited in another pane (open-buffer change via VaultIndex)
 * or changed on disk (vault-fs-changed, forwarded by Workspace via
 * notifyPreviewFileChanged) — otherwise split views show stale embeds
 * until reopened. Listeners self-prune once their element is detached.
 * ------------------------------------------------------------------ */

interface NoteEmbedListener {
  key: string;
  vaultPath: string;
  notePath: string;
  el: HTMLElement;
  refresh: () => void;
}

const noteEmbedListeners = new Set<NoteEmbedListener>();
const themeEmbedListeners = new Set<{ el: HTMLElement; refresh: () => void }>();
const previewFileListeners = new Set<(changedPaths: string[]) => void>();
let vaultContentSubscriptionInstalled = false;
let themeObserverInstalled = false;

function pruneDisconnectedNoteListeners() {
  for (const entry of [...noteEmbedListeners]) {
    if (!entry.el.isConnected) noteEmbedListeners.delete(entry);
  }
  for (const entry of [...themeEmbedListeners]) {
    if (!entry.el.isConnected) themeEmbedListeners.delete(entry);
  }
}

function ensureThemeObserver() {
  if (themeObserverInstalled || typeof MutationObserver === "undefined") return;
  themeObserverInstalled = true;
  let lastTheme = document.documentElement.dataset.colorScheme;
  const observer = new MutationObserver(() => {
    const nextTheme = document.documentElement.dataset.colorScheme;
    if (nextTheme === lastTheme) return;
    lastTheme = nextTheme;
    pruneDisconnectedNoteListeners();
    for (const entry of [...themeEmbedListeners]) {
      entry.refresh();
    }
  });
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-color-scheme"],
  });
}

function registerThemeEmbedListener(el: HTMLElement, refresh: () => void) {
  ensureThemeObserver();
  pruneDisconnectedNoteListeners();
  themeEmbedListeners.add({ el, refresh });
}

function notifyNoteKey(key: string) {
  pruneDisconnectedNoteListeners();
  for (const entry of [...noteEmbedListeners]) {
    if (entry.key === key) entry.refresh();
  }
}

function ensureVaultContentSubscription() {
  if (vaultContentSubscriptionInstalled) return;
  vaultContentSubscriptionInstalled = true;
  subscribeVaultContentChanges((relPath) => notifyNoteKey(embedPathKey(relPath)));
}

function registerNoteEmbedListener(entry: NoteEmbedListener) {
  ensureVaultContentSubscription();
  pruneDisconnectedNoteListeners();
  noteEmbedListeners.add(entry);
}

/** Subscribe to on-disk vault file changes (absolute paths). Used by
 *  preview components (e.g. NotePreview) alongside buffer subscriptions. */
export function subscribePreviewInvalidation(
  fn: (changedPaths: string[]) => void
): () => void {
  previewFileListeners.add(fn);
  return () => {
    previewFileListeners.delete(fn);
  };
}

/** Forward vault-fs-changed paths (absolute) so live embeds/previews whose
 *  target changed on disk re-render. Called by Workspace's fs listener. */
export function notifyPreviewFileChanged(changedPaths: string[]) {
  const normalized = changedPaths.map((p) => p.replace(/\\/g, "/"));
  for (const fn of [...previewFileListeners]) fn(normalized);
  pruneDisconnectedNoteListeners();
  for (const entry of [...noteEmbedListeners]) {
    const abs = `${entry.vaultPath.replace(/\/+$/, "")}/${entry.notePath}`;
    if (normalized.some((p) => p === abs || p.endsWith(`/${entry.notePath}`))) {
      entry.refresh();
    }
  }
}

/** Note content for previews: live open buffer if the note is open in any
 *  pane (split-view editing), otherwise the file on disk. */
async function readNoteSource(
  vaultPath: string,
  notePath: string,
  src: string
): Promise<string> {
  const index = getActiveVaultIndex();
  const buffered = index?.getContent(notePath) ?? index?.getContent(src);
  if (buffered !== undefined) return buffered;
  return readVaultFile(vaultPath, notePath);
}

function embedNotice(bodyEl: HTMLElement, text: string) {
  const div = document.createElement("div");
  div.className = "rn-embed-notice";
  div.textContent = text;
  bodyEl.replaceChildren(div);
}

type ResolvedEmbedOptions = EmbedHydrationOptions & {
  vaultFiles: string[];
  ancestors: string[];
  depth: number;
};

async function hydrateOne(embedEl: HTMLElement, opts: ResolvedEmbedOptions): Promise<void> {
  const { vaultPath: vp, relPath, vaultFiles, allowJs } = opts;
  const kind = embedEl.dataset.rnEmbed;
  const rawSrc = embedEl.dataset.rnSrc;
  const bodyEl = embedEl.querySelector<HTMLElement>(".rn-embed-body");
  if (!kind || !rawSrc || !bodyEl) return;

  const hashIdx = rawSrc.indexOf("#");
  const resolveTarget =
    kind === "database" && hashIdx >= 0 ? rawSrc.slice(0, hashIdx).trim() : rawSrc;
  const src =
    (vaultFiles.length > 0 ? resolveLink(resolveTarget, vaultFiles) : null) ??
    resolveVaultRelPath(relPath, resolveTarget) ??
    resolveTarget;
  const title = embedTitle(kind, rawSrc, src);
  const titleNode = embedTitleEl(title);

  try {
    if (kind === "database") {
      const tableRef =
        hashIdx >= 0 ? decodeURIComponent(rawSrc.slice(hashIdx + 1).trim()) : "";
      const mountGrid = (targetRelPath: string) => {
        bodyEl.replaceChildren(embedTitleEl(embedTitle(kind, rawSrc, targetRelPath)));
        const host = document.createElement("div");
        bodyEl.appendChild(host);
        const component = mount(DatabaseGrid, {
          target: host,
          props: {
            vaultPath: vp,
            relPath: targetRelPath,
            tableRef,
            embedded: true,
            onLayout: opts.onMeasure,
          },
        });
        const doc = embedEl.ownerDocument;
        if (doc.body) {
          const observer = new MutationObserver(() => {
            if (!embedEl.isConnected) {
              observer.disconnect();
              void unmount(component);
            }
          });
          observer.observe(doc.body, { childList: true, subtree: true });
        }
      };

      const existsInVault =
        vaultFiles.length === 0 ||
        vaultFiles.some((f) => embedPathKey(f) === embedPathKey(src));
      if (!existsInVault) {
        const baseName = resolveTarget.split("/").pop() || "Untitled database.rdb";
        const fileName = baseName.toLowerCase().endsWith(".rdb") ? baseName : `${baseName}.rdb`;
        const createRel = resolveTarget.includes("/")
          ? (resolveTarget.toLowerCase().endsWith(".rdb") ? resolveTarget : `${resolveTarget}.rdb`)
          : `.riddlenote/databases/${fileName}`;
        bodyEl.replaceChildren(titleNode);
        const box = document.createElement("div");
        box.className = "rn-embed-notice";
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "rn-btn-neutral";
        btn.textContent = `Create database "${fileName}"`;
        btn.onclick = async () => {
          btn.disabled = true;
          try {
            await dbCreate(dbAbsolutePath(vp, createRel));
            mountGrid(createRel);
            opts.onMeasure?.();
          } catch (e) {
            btn.disabled = false;
            box.textContent = `Failed to create database: ${String(e)}`;
          }
        };
        box.appendChild(btn);
        bodyEl.appendChild(box);
      } else {
        mountGrid(src);
      }
    } else if (kind === "html") {
      const rawHtml = await readVaultFile(vp, src);
      const frameId = nextIframeId("rn-embed-frame");
      registerIframeContext(frameId, vp, src, {
        vaultEntries: vaultFiles.map((relPath) => ({
          relPath,
          name: relPath.split("/").pop() ?? relPath,
          ext: relPath.split(".").pop()?.toLowerCase() ?? "",
          isDir: false,
          size: 0,
          modifiedMs: 0,
        })),
      });
      const { srcdoc, hadBlockedJs } = buildSandboxedHtmlSrcdoc(rawHtml, allowJs, frameId, {
        relPath: src,
      });
      const finalDoc = allowJs
        ? srcdoc
        : await resolveHtmlStringAssets(srcdoc, vp, src);
      const iframe = document.createElement("iframe");
      iframe.setAttribute("sandbox", allowJs ? "allow-scripts" : "");
      iframe.setAttribute("data-rn-iframe-id", frameId);
      iframe.setAttribute("title", src);
      iframe.srcdoc = finalDoc;
      iframe.addEventListener("load", () => opts.onMeasure?.());
      if (hadBlockedJs) {
        const notice = document.createElement("div");
        notice.className = "rn-js-blocked";
        notice.textContent = "JavaScript is disabled (enable in Settings → Security)";
        bodyEl.replaceChildren(titleNode, notice, iframe);
      } else {
        bodyEl.replaceChildren(titleNode, iframe);
      }
    } else if (kind === "svg") {
      const rawSvg = await readVaultFile(vp, src);
      const wrap = document.createElement("div");
      wrap.innerHTML = rawSvg;
      wrap.style.cursor = "zoom-in";
      wrap.addEventListener("click", (e) => {
        e.stopPropagation();
        const dataUrl = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(rawSvg)}`;
        openImageLightbox(dataUrl, src);
      });
      bodyEl.replaceChildren(titleNode, wrap);
    } else if (kind === "image") {
      const dataUrl = await readVaultBinaryDataUrl(vp, src);
      const img = document.createElement("img");
      img.src = dataUrl;
      img.alt = src;
      const w = embedEl.dataset.rnWidth;
      const h = embedEl.dataset.rnHeight;
      if (w) {
        img.width = Number(w);
        img.style.width = `${w}px`;
        if (!h) img.style.height = "auto";
      }
      if (h) {
        img.height = Number(h);
        img.style.height = `${h}px`;
      }
      img.addEventListener("load", () => opts.onMeasure?.());
      bodyEl.replaceChildren(titleNode, img);
    } else if (kind === "video") {
      const dataUrl = await readVaultBinaryDataUrl(vp, src);
      const video = document.createElement("video");
      video.src = dataUrl;
      video.controls = true;
      video.addEventListener("loadedmetadata", () => opts.onMeasure?.());
      bodyEl.replaceChildren(titleNode, video);
    } else if (kind === "audio") {
      const dataUrl = await readVaultBinaryDataUrl(vp, src);
      const audio = document.createElement("audio");
      audio.src = dataUrl;
      audio.controls = true;
      bodyEl.replaceChildren(titleNode, audio);
    } else if (kind === "plugin-disabled") {
      const ext = src.split(".").pop()?.toLowerCase() ?? "";
      const match = findAnyPluginForExtension(ext);
      const pluginName = match?.manifest.name ?? "Required plugin";
      embedNotice(
        bodyEl,
        `Plugin "${pluginName}" is disabled. Enable it in Settings to preview "${title}".`
      );
      bodyEl.prepend(titleNode);
      return;
    } else if (kind === "unsupported") {
      const hasMdTwin =
        vaultFiles.length > 0 &&
        vaultFiles.some((f) => embedPathKey(f) === embedPathKey(`${src}.md`));
      if (!hasMdTwin) {
        embedNotice(bodyEl, `Unsupported file type: "${title}"`);
        bodyEl.prepend(titleNode);
        return;
      }
      // Fall through to note rendering when a literal `name.ext.md` note exists.
      const notePath = `${src}.md`;
      const rawMd = await readNoteSource(vp, notePath, src);
      const sliced = extractNoteFragment(rawMd, rawSrc);
      const sub = renderMarkdownToHtml(sliced, { allowInlineJs: allowJs });
      const div = document.createElement("div");
      div.className = "rn-prose rn-embed-content";
      div.innerHTML = sub.html;
      bodyEl.replaceChildren(titleNode, div);
      postProcessRenderedHtml(div, {
        vaultPath: vp,
        relPath: notePath,
        onMeasure: opts.onMeasure,
        onOpenWikilink: opts.onOpenWikilink,
      });
      return;
    } else if (kind === "plugin") {
      const ext = src.split(".").pop()?.toLowerCase() ?? "";
      const match = findAnyPluginForExtension(ext);
      if (!match) {
        embedNotice(bodyEl, `Unsupported file type: "${title}"`);
        bodyEl.prepend(titleNode);
        return;
      }
      if (!match.enabled) {
        embedNotice(
          bodyEl,
          `Plugin "${match.manifest.name}" is disabled. Enable it in Settings to preview "${title}".`
        );
        bodyEl.prepend(titleNode);
        return;
      }
      const key = embedPathKey(src);
      const renderPluginEmbed = async () => {
        if (!pluginManager.isEnabled(match.manifest.id)) {
          embedNotice(
            bodyEl,
            `Plugin "${match.manifest.name}" is disabled. Enable it in Settings to preview "${title}".`
          );
          bodyEl.prepend(titleNode);
          return;
        }
        const rawText = await readNoteSource(vp, src, src);
        const contentHash = hashContent(rawText);
        const theme: "light" | "dark" =
          document.documentElement.dataset.colorScheme === "dark" ? "dark" : "light";
        let output = await getCachedRender({
          vaultPath: vp,
          pluginId: match.manifest.id,
          kind: "embed",
          target: src,
          contentHash,
          theme,
        });
        if (!output) {
          const lease = await pluginManager.acquire(match.manifest.id);
          if (!lease) {
            embedNotice(
              bodyEl,
              `Plugin "${match.manifest.name}" is disabled or failed to load.`
            );
            bodyEl.prepend(titleNode);
            return;
          }
          try {
            if (!lease.module.renderEmbed) {
              embedNotice(
                bodyEl,
                `Plugin "${match.manifest.name}" does not support inline previews.`
              );
              bodyEl.prepend(titleNode);
              return;
            }
            const settings = await lease.ctx.settings.load();
            output = await lease.module.renderEmbed({
              vaultPath: vp,
              relPath: src,
              rawText,
              contentHash,
              theme,
              settings,
            });
            await setCachedRender({
              vaultPath: vp,
              pluginId: match.manifest.id,
              kind: "embed",
              target: src,
              contentHash,
              theme,
              output,
            });
          } finally {
            lease.release();
          }
        }
        const wrap = document.createElement("div");
        wrap.className = "rn-plugin-embed";
        const w = embedEl.dataset.rnWidth;
        const h = embedEl.dataset.rnHeight;
        if (output.kind === "svg") {
          wrap.innerHTML = output.content;
          const svgEl = wrap.querySelector("svg");
          if (svgEl) {
            svgEl.style.maxWidth = "100%";
            svgEl.style.height = h ? `${h}px` : "auto";
            if (w) svgEl.style.width = `${w}px`;
          }
          wrap.style.cursor = "zoom-in";
          wrap.addEventListener("click", (e) => {
            e.stopPropagation();
            const dataUrl = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(output.content)}`;
            openImageLightbox(dataUrl, src);
          });
        } else if (output.kind === "image") {
          const img = document.createElement("img");
          img.src = output.content.startsWith("data:")
            ? output.content
            : `data:${output.mime ?? "image/png"};base64,${output.content}`;
          img.alt = title;
          if (w) img.style.width = `${w}px`;
          if (h) img.style.height = `${h}px`;
          img.addEventListener("load", () => opts.onMeasure?.());
          wrap.appendChild(img);
        } else {
          const frame = document.createElement("iframe");
          frame.setAttribute("sandbox", output.allowJs && allowJs ? "allow-scripts" : "");
          frame.setAttribute("title", title);
          frame.srcdoc = output.content;
          frame.addEventListener("load", () => opts.onMeasure?.());
          wrap.appendChild(frame);
        }
        bodyEl.replaceChildren(titleNode, wrap);
      };

      let rendering = false;
      let renderPending = false;
      const refresh = async () => {
        if (rendering) {
          renderPending = true;
          return;
        }
        rendering = true;
        try {
          await renderPluginEmbed();
        } catch (err) {
          embedNotice(bodyEl, `Could not load "${src}": ${String(err)}`);
          bodyEl.prepend(titleNode);
        } finally {
          rendering = false;
          opts.onMeasure?.();
          if (renderPending) {
            renderPending = false;
            void refresh();
          }
        }
      };
      registerNoteEmbedListener({
        key,
        vaultPath: vp,
        notePath: src,
        el: embedEl,
        refresh: () => void refresh(),
      });
      registerThemeEmbedListener(embedEl, () => void refresh());
      await refresh();
    } else if (kind === "typst") {
      if (!pluginManager.isEnabled("typst")) {
        embedNotice(
          bodyEl,
          `Plugin "Typst" is disabled. Enable it in Settings to preview "${title}".`
        );
        bodyEl.prepend(titleNode);
        return;
      }
      const { renderTypstPagesWithText, typstRenderSvg } = await import("$lib/api/typst");
      const res = await typstRenderSvg(vp, src, null, true);
      const wrap = document.createElement("div");
      wrap.className = "rn-typst-embed-block";
      if (res.pages.length > 0) {
        renderTypstPagesWithText(wrap, res, { inline: false });
        wrap.style.cursor = "zoom-in";
        wrap.addEventListener("click", (e) => {
          e.stopPropagation();
          const dataUrl = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(res.pages[0])}`;
          openImageLightbox(dataUrl, src);
        });
      } else {
        const errMsg = res.diagnostics.find((d) => d.severity === "error")?.message ?? "Typst error";
        const err = document.createElement("div");
        err.className = "rn-typst-embed-err";
        err.textContent = errMsg;
        wrap.appendChild(err);
      }
      bodyEl.replaceChildren(titleNode, wrap);
    } else if (kind === "pdf") {
      // First-page render (hayro) instead of an iframe data URL; opening
      // the PDF tab gives the full viewer (search/annotations/thumbs).
      const image = await pdfRenderPage(vp, src, 0, 1.5);
      const img = document.createElement("img");
      img.src = `data:image/png;base64,${image.pngBase64}`;
      img.alt = src;
      const w = embedEl.dataset.rnWidth;
      const h = embedEl.dataset.rnHeight;
      if (w) {
        img.width = Number(w);
        img.style.width = `${w}px`;
        if (!h) img.style.height = "auto";
      }
      if (h) {
        img.height = Number(h);
        img.style.height = `${h}px`;
      }
      img.addEventListener("load", () => opts.onMeasure?.());
      bodyEl.replaceChildren(titleNode, img);
    } else {
      // note
      const notePath = /\.md$/i.test(src) ? src : `${src}.md`;
      const key = embedPathKey(notePath);
      if (opts.ancestors.includes(key)) {
        embedNotice(bodyEl, `Circular embed: ${rawSrc}`);
        return;
      }
      if (opts.depth >= MAX_EMBED_DEPTH) {
        embedNotice(bodyEl, `Embed nesting limit reached: ${rawSrc}`);
        return;
      }
      // Render (and, on invalidation, re-render) this embedded note.
      // Refreshes are coalesced: notifications during a render schedule
      // exactly one more pass with the latest content.
      const renderNote = async () => {
        const rawMd = await readNoteSource(vp, notePath, src);
        const sliced = extractNoteFragment(rawMd, rawSrc);
        const sub = renderMarkdownToHtml(sliced, { allowInlineJs: allowJs });
        const div = document.createElement("div");
        div.className = "rn-prose rn-embed-content";
        div.innerHTML = sub.html;
        // Skip the title header when the content already starts with that
        // heading (whole-note `# Title`, or a section embed's own heading) —
        // the heading itself serves as the bold title, Obsidian-style.
        const firstHeadingText = div
          .querySelector("h1, h2, h3, h4, h5, h6")
          ?.textContent?.trim();
        const showTitle = !(
          firstHeadingText &&
          title &&
          firstHeadingText.toLowerCase() === title.toLowerCase()
        );
        bodyEl.replaceChildren(...(showTitle ? [titleNode, div] : [div]));

        postProcessRenderedHtml(div, {
          vaultPath: vp,
          relPath: notePath,
          onMeasure: opts.onMeasure,
          onOpenWikilink: opts.onOpenWikilink,
        });

        // Recurse: placeholders inside the embedded note (further embeds,
        // images, …) hydrate with this note as their base path / ancestor.
        await hydrateEmbeds(div, {
          vaultPath: vp,
          relPath: notePath,
          vaultFiles,
          allowJs,
          ancestors: [...opts.ancestors, key],
          depth: opts.depth + 1,
          onMeasure: opts.onMeasure,
          onOpenWikilink: opts.onOpenWikilink,
        });
      };

      let rendering = false;
      let renderPending = false;
      const refresh = async () => {
        if (rendering) {
          renderPending = true;
          return;
        }
        rendering = true;
        try {
          await renderNote();
        } catch (err) {
          bodyEl.textContent = `Could not load "${src}": ${String(err)}`;
        } finally {
          rendering = false;
          opts.onMeasure?.();
          if (renderPending) {
            renderPending = false;
            void refresh();
          }
        }
      };
      registerNoteEmbedListener({
        key,
        vaultPath: vp,
        notePath,
        el: embedEl,
        refresh: () => void refresh(),
      });
      await refresh();
    }
  } catch (err) {
    bodyEl.textContent = `Could not load "${src}": ${String(err)}`;
  } finally {
    opts.onMeasure?.();
  }
}

/**
 * Hydrate every unclaimed `[data-rn-embed]` placeholder under `root`.
 * Already-claimed placeholders are skipped, so re-running after new content
 * is inserted only loads the new ones.
 */
export async function hydrateEmbeds(
  root: HTMLElement,
  opts: EmbedHydrationOptions & { depth?: number }
): Promise<void> {
  // Include `root` itself: in the live editor the EmbedWidget element *is*
  // the placeholder, and querySelectorAll only searches descendants.
  const els: HTMLElement[] = [];
  if (
    root.matches("[data-rn-embed]:not([data-rn-embed-state])")
  ) {
    els.push(root);
  }
  els.push(
    ...root.querySelectorAll<HTMLElement>("[data-rn-embed]:not([data-rn-embed-state])")
  );
  if (els.length === 0) return;
  const full: ResolvedEmbedOptions = {
    vaultFiles: [],
    ancestors: [],
    depth: 0,
    ...opts,
  };
  // Claim synchronously before any await so concurrent calls don't double-load.
  for (const el of els) el.dataset.rnEmbedState = "loading";
  await Promise.all(els.map((el) => hydrateOne(el, full)));
}
