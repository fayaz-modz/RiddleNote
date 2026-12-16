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
  import { getTaskStatus, isTaskMarker } from "$lib/markdown/taskStatus";
  import { extractNoteCssClasses } from "$lib/markdown/propertyTypes";
  import { getActiveVaultIndex } from "$lib/markdown/vaultIndex.svelte";
  import { buildVaultTables, createRiddleHost, queryResultTable, renderRiddleViewInto, riddleSrcdoc } from "$lib/markdown/riddle";
  import { formatDbValue, vaultQuery } from "$lib/api/database";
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

  // ---- sql: / js: executable blocks (P2) -----------------------------------

  async function hydrateSqlBlocks(el: HTMLElement) {
    const blocks = el.querySelectorAll<HTMLElement>(
      "[data-rn-sql]:not([data-rn-done]), [data-rn-sql-inline]:not([data-rn-done])"
    );
    for (const block of blocks) {
      block.dataset.rnDone = "true";
      const inline = block.hasAttribute("data-rn-sql-inline");
      const src =
        block.querySelector(".rn-sql-src-inline, .rn-sql-src")?.textContent ?? "";
      try {
        const res = await vaultQuery(buildVaultTables(getActiveVaultIndex()), src);
        if (!block.isConnected) continue;
        const single =
          inline && res.rows.length === 1 && res.rows[0].length === 1
            ? formatDbValue(res.rows[0][0])
            : null;
        if (single !== null) {
          block.replaceChildren(document.createTextNode(single));
          continue;
        }
        block.replaceChildren(queryResultTable(res));
        if (res.truncated) {
          const note = document.createElement("div");
          note.className = "rn-sql-note";
          note.textContent = "… (result truncated)";
          block.appendChild(note);
        }
      } catch (e) {
        if (!block.isConnected) continue;
        const errBox = document.createElement("div");
        errBox.className = "rn-sql-error";
        errBox.textContent = String(e);
        const pre = document.createElement("pre");
        pre.className = inline ? "rn-sql-src-inline" : "rn-sql-src";
        pre.textContent = src;
        block.replaceChildren(errBox, pre);
      }
    }
  }

  type RiddleFrameEntry = { block: HTMLElement; iframe: HTMLIFrameElement; result: HTMLElement };

  function hydrateJsBlocks(el: HTMLElement, frames: Map<string, RiddleFrameEntry>, jsEnabled: boolean) {
    let idx = 0;
    const blocks = el.querySelectorAll<HTMLElement>(
      "[data-rn-js]:not([data-rn-done]), [data-rn-js-inline]:not([data-rn-done])"
    );
    for (const block of blocks) {
      block.dataset.rnDone = "true";
      const inline = block.hasAttribute("data-rn-js-inline");
      const code = block.querySelector(".rn-js-src-inline, .rn-js-src")?.textContent ?? "";
      if (!jsEnabled) {
        const note = document.createElement("span");
        note.className = "rn-sql-error";
        note.textContent = "JavaScript is disabled in Settings → Security (js: blocks are shown as code).";
        const pre = document.createElement("pre");
        pre.className = inline ? "rn-js-src-inline" : "rn-js-src";
        pre.textContent = code;
        block.replaceChildren(note, pre);
        continue;
      }
      const iframe = document.createElement("iframe");
      iframe.className = "rn-js-frame";
      iframe.setAttribute("sandbox", "allow-scripts");
      iframe.title = "js block";
      iframe.style.height = "1px";
      iframe.style.opacity = "0.01";
      iframe.srcdoc = riddleSrcdoc(code, relPath ?? "", inline);
      const result = document.createElement(inline ? "span" : "div");
      result.className = "rn-js-result";
      block.replaceChildren(iframe, result);
      const key = `js-${idx++}`;
      frames.set(key, { block, iframe, result });
    }
  }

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

    void hydrateSqlBlocks(el);
    const riddleHost = createRiddleHost({ vaultPath: vp, relPath: relPath ?? "", vaultEntries });
    const riddleFrames = new Map<string, RiddleFrameEntry>();
    hydrateJsBlocks(el, riddleFrames, jsEnabled);
    const onRiddleMessage = (event: MessageEvent) => {
      const d = event.data as Record<string, unknown> | null;
      if (!d || typeof d !== "object") return;
      let entry: RiddleFrameEntry | undefined;
      for (const v of riddleFrames.values()) {
        if (event.source === v.iframe.contentWindow) { entry = v; break; }
      }
      if (!entry) return;
      if (d.type === "rn-riddle-call") {
        const target = entry;
        const args = d as Record<string, unknown>;
        void (async () => {
          try {
            const result = await riddleHost.handle(String(d.method ?? ""), args);
            target.iframe.contentWindow?.postMessage(
              { type: "rn-riddle-response", id: d.id, result }, "*");
          } catch (e) {
            target.iframe.contentWindow?.postMessage(
              { type: "rn-riddle-response", id: d.id, error: String(e) }, "*");
          }
        })();
      } else if (d.type === "rn-riddle-view") {
        renderRiddleViewInto(entry.result, d);
      }
    };
    window.addEventListener("message", onRiddleMessage);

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
      window.removeEventListener("message", onRiddleMessage);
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

      {@html parsed.html}
    </article>
  </div>
  {#if statusMenu}
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="rn-preview-status-backdrop"
      onclick={() => (statusMenu = null)}
      oncontextmenu={(e) => {
        e.preventDefault();
        statusMenu = null;
      }}
    >
      <div
        class="rn-preview-status-menu"
        role="menu"
        style={`left: ${statusMenu.x}px; top: ${statusMenu.y}px;`}
        onclick={(e) => e.stopPropagation()}
        onkeydown={(e) => {
          if (e.key === "Escape") statusMenu = null;
        }}
      >
        {#each TASK_STATUS_ORDER as marker (marker)}
          {@const status = getTaskStatus(marker)}
          {#if status}
            <button
              type="button"
              class="rn-preview-status-item"
              class:is-active={status.marker === statusMenu.current}
              role="menuitem"
              title={status.label}
              onclick={() => {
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
            </button>
          {/if}
        {/each}
      </div>
    </div>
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
