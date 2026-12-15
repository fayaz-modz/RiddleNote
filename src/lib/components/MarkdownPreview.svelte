<script lang="ts">
  import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
  import { scrollElementToCenter } from "$lib/editor/livePreview";
  import {
    attachCodeCopyButtons,
    buildSandboxedHtmlSrcdoc,
    installIframeHeightListener,
    registerIframeContext,
    resolveDomVaultAssets,
    resolveHtmlStringAssets,
  } from "$lib/markdown/htmlUtils";
  import { mount, unmount } from "svelte";
  import NotePreview from "$lib/components/NotePreview.svelte";
  import PdfViewer from "$lib/components/PdfViewer.svelte";
  import { embedPathKey, hydrateEmbeds } from "$lib/markdown/embeds";
  import { highlightCodeBlocks } from "$lib/markdown/codeHighlight";
  import { renderMermaidInto } from "$lib/markdown/mermaidUtils";
  import { renderMarkdownToHtml } from "$lib/markdown/renderer";
  import { extractNoteCssClasses } from "$lib/markdown/propertyTypes";
  import type { VaultEntry } from "$lib/types";

  interface Props {
    vaultPath: string;
    relPath?: string;
    vaultEntries?: VaultEntry[];
    content: string;
    allowInlineJs?: boolean;
    onOpenWikilink: (target: string) => void;
    onChange?: (next: string) => void;
  }

  let {
    vaultPath,
    relPath = "",
    vaultEntries = [],
    content,
    allowInlineJs = false,
    onOpenWikilink,
    onChange,
  }: Props = $props();

  let ext = $derived(relPath.split(".").pop()?.toLowerCase() ?? "md");
  let noteTitle = $derived(
    relPath.split("/").pop()?.replace(/\.md$/i, "") ?? relPath
  );
  let isHtmlFile = $derived(ext === "html" || ext === "htm");
  let isSvgFile = $derived(ext === "svg");
  let isPdfFile = $derived(ext === "pdf");
  let containerEl = $state<HTMLElement | null>(null);
  let fnPopover = $state<{ html: string; x: number; y: number } | null>(null);
  let fnHideTimer: ReturnType<typeof setTimeout> | null = null;
  let fnHighlightTimer: ReturnType<typeof setTimeout> | null = null;
  let parsed = $derived(
    isHtmlFile || isSvgFile || isPdfFile
      ? { frontmatter: [], html: "" }
      : renderMarkdownToHtml(content, { allowInlineJs })
  );

  let htmlFileFrameId = $derived(`rn-html-file-${relPath || "root"}`);
  let htmlFileDoc = $derived.by(() => {
    if (!isHtmlFile) return "";
    if (vaultPath) {
      registerIframeContext(htmlFileFrameId, vaultPath, relPath);
    }
    return buildSandboxedHtmlSrcdoc(content, allowInlineJs, htmlFileFrameId).srcdoc;
  });

  $effect(() => {
    installIframeHeightListener();
    const el = containerEl;
    const _html = parsed.html;
    const vp = vaultPath;
    const jsEnabled = allowInlineJs;
    if (!el || !vp || isHtmlFile || isSvgFile) return;

    attachCodeCopyButtons(el);
    resolveDomVaultAssets(el, vp, relPath);
    void highlightCodeBlocks(el);

    for (const mermaidEl of el.querySelectorAll<HTMLElement>("[data-rn-mermaid]")) {
      const code = mermaidEl.querySelector(".rn-mermaid-src")?.textContent ?? "";
      if (code.trim()) {
        void renderMermaidInto(mermaidEl, code, onOpenWikilink);
      }
    }

    for (const inlineFrame of el.querySelectorAll<HTMLIFrameElement>(
      "[data-rn-inline-html] iframe[data-rn-iframe-id]"
    )) {
      const fid = inlineFrame.dataset.rnIframeId;
      if (fid) registerIframeContext(fid, vp, relPath);
      if (!jsEnabled && inlineFrame.srcdoc) {
        const raw = inlineFrame.srcdoc;
        void resolveHtmlStringAssets(raw, vp, relPath).then((resolvedDoc) => {
          if (inlineFrame.isConnected) inlineFrame.srcdoc = resolvedDoc;
        });
      }
    }

    const vaultFiles = vaultEntries.filter((e) => !e.isDir).map((e) => e.relPath);
    // Note embeds render as live NotePreview components (reactive to edits
    // in other panes / disk changes); all other embed kinds go through the
    // shared hydrator, which also expands anything nested inside them.
    const mountedPreviews: Array<Record<string, unknown>> = [];
    for (const embedEl of el.querySelectorAll<HTMLElement>(
      '[data-rn-embed="note"]:not([data-rn-embed-state])'
    )) {
      const target = embedEl.dataset.rnSrc;
      const bodyEl = embedEl.querySelector<HTMLElement>(".rn-embed-body");
      if (!target || !bodyEl) continue;
      embedEl.dataset.rnEmbedState = "loading";
      mountedPreviews.push(
        mount(NotePreview, {
          target: bodyEl,
          props: {
            vaultPath: vp,
            relPath,
            target,
            vaultFiles,
            allowInlineJs: jsEnabled,
            ancestors: relPath ? [embedPathKey(relPath)] : [],
            onOpenWikilink,
          },
        })
      );
    }
    void hydrateEmbeds(el, {
      vaultPath: vp,
      relPath,
      vaultFiles,
      allowJs: jsEnabled,
      ancestors: relPath ? [embedPathKey(relPath)] : [],
      onOpenWikilink,
    });
    return () => {
      for (const preview of mountedPreviews) void unmount(preview);
    };
  });

  function handleContainerClick(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    if (
      target instanceof HTMLInputElement &&
      target.type === "checkbox" &&
      target.dataset.rnCbIndex !== undefined &&
      onChange
    ) {
      const targetIdx = Number(target.dataset.rnCbIndex);
      let seen = 0;
      const updated = content.replace(
        /^((?:\s*(?:>\s*)*)(?:[-*+]|\d+[.)])\s+)\[([ xX])\]/gm,
        (full, prefix: string, state: string) => {
          if (seen++ === targetIdx) {
            return `${prefix}[${state.toLowerCase() === "x" ? " " : "x"}]`;
          }
          return full;
        }
      );
      onChange(updated);
      return;
    }

    const linkBtn = target?.closest<HTMLElement>("[data-rn-wikilink]");
    if (linkBtn?.dataset.rnWikilink) {
      event.preventDefault();
      onOpenWikilink(linkBtn.dataset.rnWikilink);
      return;
    }

    const vaultAnchor = target?.closest<HTMLAnchorElement>("a[data-rn-vault-href]");
    if (vaultAnchor?.dataset.rnVaultHref) {
      event.preventDefault();
      onOpenWikilink(vaultAnchor.dataset.rnVaultHref);
      return;
    }

    const fnAnchor = target?.closest<HTMLAnchorElement>('a[href^="#rn-fn"]');
    if (fnAnchor && containerEl) {
      const targetId = fnAnchor.getAttribute("href")?.slice(1);
      const dest = targetId ? containerEl.querySelector<HTMLElement>(`#${CSS.escape(targetId)}`) : null;
      if (dest) {
        event.preventDefault();
        fnPopover = null;
        if (fnHighlightTimer) clearTimeout(fnHighlightTimer);
        for (const prev of containerEl.querySelectorAll(".is-fn-highlighted")) {
          prev.classList.remove("is-fn-highlighted");
        }
        const highlightEl = dest.closest<HTMLElement>("li, .rn-footnote-ref") ?? dest;
        void highlightEl.offsetWidth;
        highlightEl.classList.add("is-fn-highlighted");
        scrollElementToCenter(
          containerEl.closest<HTMLElement>(".rn-preview-pane"),
          highlightEl
        );
        fnHighlightTimer = setTimeout(() => {
          highlightEl.classList.remove("is-fn-highlighted");
          fnHighlightTimer = null;
        }, 2100);
      }
      return;
    }

    if (target instanceof HTMLImageElement && target.src) {
      event.preventDefault();
      openImageLightbox(target.src, target.alt);
    }
  }

  function handleContainerMouseOver(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    const ref = target?.closest<HTMLElement>(".rn-footnote-ref[data-rn-fn-id]");
    if (!ref || !containerEl) return;
    if (fnHideTimer) {
      clearTimeout(fnHideTimer);
      fnHideTimer = null;
    }
    const id = ref.dataset.rnFnId;
    const li = id ? containerEl.querySelector<HTMLElement>(`#rn-fn-${CSS.escape(id)}`) : null;
    if (!li) return;
    const clone = li.cloneNode(true) as HTMLElement;
    clone.querySelectorAll(".rn-footnote-backref").forEach((b) => b.remove());
    const rect = ref.getBoundingClientRect();
    fnPopover = {
      html: clone.innerHTML,
      x: Math.max(12, Math.min(rect.left, window.innerWidth - 360)),
      y: rect.bottom + 6,
    };
  }

  function handleContainerMouseOut(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    if (!target?.closest(".rn-footnote-ref, .rn-footnote-popover")) return;
    if (fnHideTimer) clearTimeout(fnHideTimer);
    fnHideTimer = setTimeout(() => {
      fnPopover = null;
      fnHideTimer = null;
    }, 180);
  }
</script>

{#if isHtmlFile}
  <div class="rn-html-preview-wrap" data-rn-preview="html">
    <iframe
      class="rn-html-frame"
      sandbox={allowInlineJs ? "allow-scripts" : ""}
      data-rn-iframe-id={htmlFileFrameId}
      srcdoc={htmlFileDoc}
      title={relPath || "HTML Preview"}
    ></iframe>
  </div>
{:else if isPdfFile}
  <div class="rn-html-preview-wrap" data-rn-preview="pdf">
    <PdfViewer {vaultPath} {relPath} />
  </div>
{:else if isSvgFile}
  <div class="rn-preview-pane" data-rn-preview="svg">
    <div class="rn-prose">
      {@html content}
    </div>
  </div>
{:else}
  {@const noteCssClasses = extractNoteCssClasses(parsed.frontmatter)}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <!-- svelte-ignore a11y_mouse_events_have_key_events -->
  <div
    class={noteCssClasses ? `rn-preview-pane ${noteCssClasses}` : "rn-preview-pane"}
    onclick={handleContainerClick}
    onmouseover={handleContainerMouseOver}
    onmouseout={handleContainerMouseOut}
  >
    <article class="rn-prose" bind:this={containerEl}>
      {#if noteTitle}
        <header class="rn-doc-header rn-doc-header-preview">
          <h1 class="rn-doc-title">{noteTitle}</h1>
          {#if parsed.frontmatter.length > 0}
            <div class="rn-frontmatter" data-rn-frontmatter="true">
              {#each parsed.frontmatter as prop (prop.key)}
                <span class="rn-prop-chip">
                  <span class="rn-prop-key">{prop.key}:</span>
                  <span>{prop.value}</span>
                </span>
              {/each}
            </div>
          {/if}
        </header>
      {/if}

      {@html parsed.html}
    </article>
  </div>
  {#if fnPopover}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="rn-footnote-popover rn-prose"
      style={`left: ${fnPopover.x}px; top: ${fnPopover.y}px;`}
      onmouseenter={() => {
        if (fnHideTimer) {
          clearTimeout(fnHideTimer);
          fnHideTimer = null;
        }
      }}
      onmouseleave={() => {
        fnPopover = null;
      }}
    >
      {@html fnPopover.html}
    </div>
  {/if}
{/if}
