<script lang="ts">
  import { Menu, MenuContent, MenuItem } from "@ui-sdk/svelte/menu";
  import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
  import { openMermaidLightbox } from "$lib/markdown/mermaidUtils";
  import { scrollElementToCenter } from "$lib/editor/livePreview";
  import {
    buildSandboxedHtmlSrcdoc,
    installIframeHeightListener,
    nextIframeId,
    registerIframeContext,
    resolveHtmlStringAssets,
  } from "$lib/markdown/htmlUtils";
  import { mount, unmount } from "svelte";
  import NotePreview from "$lib/components/NotePreview.svelte";
  import PdfViewer from "$lib/components/PdfViewer.svelte";
  import { embedPathKey, hydrateEmbeds, postProcessRenderedHtml } from "$lib/markdown/embeds";
  import { renderMarkdownToHtml } from "$lib/markdown/renderer";
  import { getTaskStatus, isTaskMarker } from "$lib/markdown/taskStatus";
  import { extractNoteCssClasses } from "$lib/markdown/propertyTypes";
  import { disposeNotebookRuntime, hydrateRiddleBlocks } from "$lib/markdown/riddle";
  import {
    buildNotebookSrcdoc,
    collectNotebookStyles,
    shouldUseNotebookFrame,
  } from "$lib/markdown/notebookFrame";
  import { readVaultFile } from "$lib/api/vault";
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

  const instanceId = nextIframeId("nb");
  let notebookId = $derived(`${instanceId}:${relPath || "root"}`);
  let htmlFileFrameId = $derived(`${instanceId}-html-${relPath || "root"}`);
  let htmlFileDoc = $derived.by(() => {
    if (!isHtmlFile) return "";
    if (vaultPath) {
      registerIframeContext(htmlFileFrameId, vaultPath, relPath, {
        vaultEntries,
      });
    }
    return buildSandboxedHtmlSrcdoc(content, allowInlineJs, htmlFileFrameId, {
      relPath,
      autoHeight: false,
    }).srcdoc;
  });

  let useNotebookFrame = $derived(
    !isHtmlFile &&
      !isSvgFile &&
      !isPdfFile &&
      shouldUseNotebookFrame(content, allowInlineJs, parsed.frontmatter)
  );
  let notebookFrameEl = $state<HTMLIFrameElement | null>(null);
  let notebookFrameId = $derived(`${instanceId}-nbframe-${relPath || "root"}`);
  let notebookDoc = $derived.by(() => {
    if (!useNotebookFrame) return "";
    if (vaultPath) {
      registerIframeContext(notebookFrameId, vaultPath, relPath, {
        vaultEntries,
        notebookId,
      });
    }
    const noteCssClasses = extractNoteCssClasses(parsed.frontmatter)
      .split(/\s+/)
      .filter(Boolean);
    return buildNotebookSrcdoc({
      frameId: notebookFrameId,
      notebookId,
      relPath,
      renderedHtml: parsed.html,
      noteCssClasses,
    });
  });

  $effect(() => {
    if (!useNotebookFrame) return;
    const frame = notebookFrameEl;
    const fid = notebookFrameId;
    const vp = vaultPath;
    const jsEnabled = allowInlineJs;
    if (!frame || !vp) return;
    installIframeHeightListener();

    const onMessage = (event: MessageEvent) => {
      if (event.source !== frame.contentWindow) return;
      const d = event.data as Record<string, unknown> | null;
      if (!d || typeof d !== "object" || d.id !== fid) return;

      if (d.type === "rn-nb-wikilink" && typeof d.target === "string") {
        onOpenWikilink(d.target);
        return;
      }
      if (d.type === "rn-nb-task" && typeof d.index === "number" && onChange) {
        setTaskMarker(d.index, d.checked ? "x" : " ");
        return;
      }
      if (d.type === "rn-nb-embed-html-req" && typeof d.reqId === "string" && typeof d.src === "string") {
        const reqId = d.reqId;
        const src = d.src;
        void (async () => {
          try {
            const match = vaultEntries.find(
              (e) =>
                !e.isDir &&
                (e.relPath.toLowerCase() === src.toLowerCase() ||
                  e.name.toLowerCase() === src.toLowerCase())
            );
            const targetRel = match ? match.relPath : src;
            const rawHtml = await readVaultFile(vp, targetRel);
            const childFrameId = nextIframeId("rn-embed-frame");
            registerIframeContext(childFrameId, vp, targetRel, {
              vaultEntries,
            });
            const { srcdoc } = buildSandboxedHtmlSrcdoc(rawHtml, jsEnabled, childFrameId, {
              relPath: targetRel,
            });
            const finalDoc = jsEnabled ? srcdoc : await resolveHtmlStringAssets(srcdoc, vp, targetRel);
            frame.contentWindow?.postMessage(
              {
                type: "rn-nb-embed-html-res",
                reqId,
                ok: true,
                frameId: childFrameId,
                allowJs: jsEnabled,
                srcdoc: finalDoc,
              },
              "*"
            );
          } catch (err) {
            frame.contentWindow?.postMessage(
              { type: "rn-nb-embed-html-res", reqId, ok: false, error: String(err) },
              "*"
            );
          }
        })();
      }
    };

    window.addEventListener("message", onMessage);

    // Hot-push updated theme / plugin CSS into the live notebook frame without reloading it.
    const pushTheme = () => {
      if (!frame.contentWindow) return;
      const snap = collectNotebookStyles();
      frame.contentWindow.postMessage(
        { type: "rn-nb-theme", css: snap.css, colorScheme: snap.colorScheme, rootAttrs: snap.rootAttrs },
        "*"
      );
    };
    const mo = new MutationObserver(pushTheme);
    mo.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-color-scheme", "class", "style", "data-theme"],
    });

    return () => {
      window.removeEventListener("message", onMessage);
      mo.disconnect();
    };
  });

  $effect(() => {
    installIframeHeightListener();
    const el = containerEl;
    const _html = parsed.html;
    const vp = vaultPath;
    const jsEnabled = allowInlineJs;
    if (!el || !vp || isHtmlFile || isSvgFile || useNotebookFrame) return;

    postProcessRenderedHtml(el, { vaultPath: vp, relPath, onOpenWikilink });

    const nbId = notebookId;
    const detachRiddle = hydrateRiddleBlocks(el, {
      vaultPath: vp,
      relPath,
      allowJs: jsEnabled,
      vaultEntries,
      notebookId: nbId,
    });

    for (const inlineFrame of el.querySelectorAll<HTMLIFrameElement>(
      "[data-rn-inline-html] iframe[data-rn-iframe-id]"
    )) {
      const fid = inlineFrame.dataset.rnIframeId;
      if (fid) {
        registerIframeContext(fid, vp, relPath, {
          vaultEntries,
          notebookId: nbId,
        });
      }
      if (jsEnabled && inlineFrame.srcdoc && fid && !inlineFrame.dataset.rnNbBound) {
        inlineFrame.dataset.rnNbBound = "true";
        const injected = `<script>window.__rnFrameId=${JSON.stringify(fid)};window.__rnNotebookId=${JSON.stringify(nbId)};<\/script>`;
        if (inlineFrame.srcdoc.includes("<head>")) {
          inlineFrame.srcdoc = inlineFrame.srcdoc.replace("<head>", `<head>${injected}`);
        } else {
          inlineFrame.srcdoc = injected + inlineFrame.srcdoc;
        }
      }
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
      detachRiddle();
      disposeNotebookRuntime(nbId);
      for (const preview of mountedPreviews) void unmount(preview);
    };
  });

  const TASK_STATUS_ORDER = [
    " ", "x", "/", "-", ">", "<", "?", "!", "i", "l", "b", "u", "d", '"', "n", "p", "c", "*",
  ];
  let statusMenu = $state<{ x: number; y: number; index: number; current: string } | null>(null);

  function setTaskMarker(index: number, marker: string) {
    if (!onChange) return;
    let seen = 0;
    const updated = content.replace(
      /^((?:\s*(?:>\s*)*)(?:[-*+]|\d+[.)])\s+)\[([^\]\n])\]/gm,
      (full, prefix: string, state: string) => {
        if (!isTaskMarker(state)) return full;
        if (seen++ === index) return `${prefix}[${marker}]`;
        return full;
      }
    );
    onChange(updated);
  }

  function openTaskStatusMenu(index: number, current: string, x: number, y: number) {
    if (!onChange) return;
    statusMenu = {
      index,
      current: current.toLowerCase(),
      x: Math.max(8, Math.min(x, window.innerWidth - 230)),
      y: Math.max(8, Math.min(y, window.innerHeight - 360)),
    };
  }

  function handleContainerContextMenu(event: MouseEvent) {
    if (!containerEl || !onChange) return;
    const target = event.target as Element | null;
    const li = target?.closest?.("li.rn-task-item, li.rn-task-star") as HTMLElement | null;
    if (!li) return;
    const isTask =
      (target instanceof HTMLInputElement && target.type === "checkbox") ||
      Boolean(target?.closest(".cm-rn-marker-status, .cm-rn-star"));
    if (!isTask || li.dataset.rnTaskIndex === undefined) return;
    event.preventDefault();
    const current = li.dataset.rnTask ?? (li.querySelector<HTMLInputElement>('input[type="checkbox"]')?.checked ? "x" : " ");
    openTaskStatusMenu(Number(li.dataset.rnTaskIndex), current, event.clientX, event.clientY);
  }

  function handleContainerClick(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    const markerEl = target?.closest?.(".cm-rn-marker-status, .cm-rn-star") as HTMLElement | null;
    if (markerEl && containerEl && onChange) {
      const li = markerEl.closest("li.rn-task-item, li.rn-task-star") as HTMLElement | null;
      if (li?.dataset.rnTaskIndex !== undefined) {
        event.preventDefault();
        const rect = markerEl.getBoundingClientRect();
        openTaskStatusMenu(
          Number(li.dataset.rnTaskIndex),
          li.dataset.rnTask ?? " ",
          rect.left,
          rect.bottom + 4
        );
        return;
      }
    }
    if (
      target instanceof HTMLInputElement &&
      target.type === "checkbox" &&
      target.dataset.rnCbIndex !== undefined &&
      onChange
    ) {
      const li = target.closest("li.rn-task-item") as HTMLElement | null;
      if (li?.dataset.rnTaskIndex !== undefined) {
        setTaskMarker(Number(li.dataset.rnTaskIndex), target.checked ? " " : "x");
      } else {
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
      }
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

    const mermaidSvg = target?.closest<SVGSVGElement>(".rn-mermaid svg");
    if (mermaidSvg) {
      event.preventDefault();
      openMermaidLightbox(mermaidSvg);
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
    oncontextmenu={handleContainerContextMenu}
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

      {#if useNotebookFrame}
        <iframe
          bind:this={notebookFrameEl}
          class="rn-html-frame rn-notebook-frame"
          sandbox="allow-scripts"
          data-rn-iframe-id={notebookFrameId}
          srcdoc={notebookDoc}
          title={relPath || "Notebook Preview"}
          style="width:100%;border:0;min-height:120px;"
        ></iframe>
      {:else}
        {@html parsed.html}
      {/if}
    </article>
  </div>
  {#if statusMenu}
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <Menu
      open={true}
      onOpenChange={(open) => {
        if (!open) statusMenu = null;
      }}
    >
      <MenuContent
        presentation="auto"
        anchor={{ x: statusMenu.x, y: statusMenu.y }}
        class="rn-preview-status-menu"
      >
        {#each TASK_STATUS_ORDER as marker (marker)}
          {@const status = getTaskStatus(marker)}
          {#if status}
            <MenuItem
              class={status.marker === statusMenu.current ? "rn-preview-status-item is-active" : "rn-preview-status-item"}
              title={status.label}
              onSelect={() => {
                const menu = statusMenu;
                statusMenu = null;
                if (menu) setTaskMarker(menu.index, status.marker);
              }}
            >
              <span class="rn-preview-status-icon" data-rn-status={status.marker}>
                {#if status.marker === "*"}
                  <span class="cm-rn-star">★</span>
                {:else if status.icon}
                  <svg class="cm-rn-status-icon" viewBox="0 0 256 256" aria-hidden="true">
                    <path fill="currentColor" d={status.icon} />
                  </svg>
                {/if}
              </span>
              <span class="rn-preview-status-label">{status.label}</span>
            </MenuItem>
          {/if}
        {/each}
      </MenuContent>
    </Menu>
  {/if}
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
