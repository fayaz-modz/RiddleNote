<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { onDestroy } from "svelte";
  import {
    typstRenderSvg,
    type TypstDiagnostic,
    type TypstLink,
    type TypstPageSize,
    type TypstTextSpan,
  } from "$lib/api/typst";
  import { getTypstPluginSettings } from "$lib/settings/typstPlugin";
  import { openExternalUrl } from "$lib/utils/openExternal";

  interface Props {
    vaultPath: string;
    relPath: string;
    source: string;
    onJumpToLine?: (line: number, column: number) => void;
    onDiagnostics?: (diags: TypstDiagnostic[]) => void;
    onHidePreview?: () => void;
  }

  let {
    vaultPath,
    relPath,
    source,
    onJumpToLine,
    onDiagnostics,
    onHidePreview,
  }: Props = $props();

  let pages = $state<string[]>([]);
  let pageSizes = $state<TypstPageSize[]>([]);
  let pageText = $state<TypstTextSpan[][]>([]);
  let pageLinks = $state<TypstLink[][]>([]);
  let highlightTarget = $state<{ page: number; y: number } | null>(null);
  let highlightTimer: ReturnType<typeof setTimeout> | null = null;
  let diagnostics = $state<TypstDiagnostic[]>([]);
  let compileMs = $state(0);
  let compiling = $state(false);
  let compileError = $state<string | null>(null);
  let zoom = $state(100);
  let mountedPages = $state<Set<number>>(new Set([0, 1, 2]));
  let scrollerEl = $state<HTMLElement | null>(null);
  let terminalHeight = $state(130);
  let outputLogs = $state<Array<{ stage: string; message: string }>>([]);

  $effect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    void listen<{ stage: string; message: string }>(
      "typst-package-progress",
      (ev) => {
        if (cancelled) return;
        const msg = ev.payload.message?.trim();
        if (!msg) return;
        outputLogs = [...outputLogs.slice(-24), { stage: ev.payload.stage, message: msg }];
      }
    ).then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  });

  function startTerminalResize(e: PointerEvent) {
    e.preventDefault();
    const startY = e.clientY;
    const startH = terminalHeight;
    const target = e.currentTarget as HTMLElement;
    target.setPointerCapture(e.pointerId);
    const onMove = (ev: PointerEvent) => {
      terminalHeight = Math.max(64, Math.min(420, startH + (startY - ev.clientY)));
    };
    const onUp = () => {
      target.removeEventListener("pointermove", onMove);
      target.removeEventListener("pointerup", onUp);
      target.removeEventListener("pointercancel", onUp);
    };
    target.addEventListener("pointermove", onMove);
    target.addEventListener("pointerup", onUp);
    target.addEventListener("pointercancel", onUp);
  }

  let compileTimer: ReturnType<typeof setTimeout> | null = null;
  let compileSeq = 0;
  let hasInitialCompile = false;

  async function runCompile(vp: string, rp: string, src: string) {
    const seq = ++compileSeq;
    compiling = true;
    compileError = null;
    try {
      const settings = await getTypstPluginSettings(vp);
      const res = await typstRenderSvg(vp, rp, src, settings.autoFetchPackages);
      if (seq !== compileSeq) return;
      diagnostics = res.diagnostics;
      compileMs = res.compileMs;
      onDiagnostics?.(res.diagnostics);
      if (res.pages.length > 0) {
        pages = res.pages;
        pageSizes = res.pageSizes;
        pageText = res.pageText ?? [];
        pageLinks = res.pageLinks ?? [];
      } else if (pages.length === 0) {
        pageSizes = [];
        pageText = [];
        pageLinks = [];
      }
    } catch (err) {
      if (seq !== compileSeq) return;
      compileError = String(err);
    } finally {
      if (seq === compileSeq) {
        compiling = false;
      }
    }
  }

  $effect(() => {
    const vp = vaultPath;
    const rp = relPath;
    const src = source;
    if (!vp || !rp) return;
    if (compileTimer) clearTimeout(compileTimer);
    if (!hasInitialCompile) {
      hasInitialCompile = true;
      void runCompile(vp, rp, src);
      return;
    }
    compileTimer = setTimeout(() => {
      compileTimer = null;
      void runCompile(vp, rp, src);
    }, 240);
  });

  $effect(() => {
    const root = scrollerEl;
    if (!root) return;

    const setZoomAt = (rawNext: number, clientX: number, clientY: number) => {
      const next = Math.max(50, Math.min(250, rawNext));
      if (next === zoom) return;
      const rect = root.getBoundingClientRect();
      const px = clientX - rect.left;
      const py = clientY - rect.top;
      const contentX = root.scrollLeft + px;
      const contentY = root.scrollTop + py;
      const ratio = next / zoom;
      zoom = next;
      requestAnimationFrame(() => {
        root.scrollLeft = contentX * ratio - px;
        root.scrollTop = contentY * ratio - py;
      });
    };

    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const step = e.deltaY < 0 ? 10 : -10;
      setZoomAt(zoom + step, e.clientX, e.clientY);
    };

    let pinchStartDist = 0;
    let pinchStartZoom = 100;
    const touchDist = (t1: Touch, t2: Touch) =>
      Math.hypot(t2.clientX - t1.clientX, t2.clientY - t1.clientY);

    const onTouchStart = (e: TouchEvent) => {
      if (e.touches.length === 2) {
        pinchStartDist = touchDist(e.touches[0], e.touches[1]);
        pinchStartZoom = zoom;
      }
    };
    const onTouchMove = (e: TouchEvent) => {
      if (e.touches.length === 2 && pinchStartDist > 0) {
        if (e.cancelable) e.preventDefault();
        const t0 = e.touches[0];
        const t1 = e.touches[1];
        const dist = touchDist(t0, t1);
        const midX = (t0.clientX + t1.clientX) / 2;
        const midY = (t0.clientY + t1.clientY) / 2;
        setZoomAt(Math.round(pinchStartZoom * (dist / pinchStartDist)), midX, midY);
      }
    };
    const onTouchEnd = (e: TouchEvent) => {
      if (e.touches.length < 2) pinchStartDist = 0;
    };

    root.addEventListener("wheel", onWheel, { passive: false });
    root.addEventListener("touchstart", onTouchStart, { passive: true });
    root.addEventListener("touchmove", onTouchMove, { passive: false });
    root.addEventListener("touchend", onTouchEnd, { passive: true });
    root.addEventListener("touchcancel", onTouchEnd, { passive: true });
    return () => {
      root.removeEventListener("wheel", onWheel);
      root.removeEventListener("touchstart", onTouchStart);
      root.removeEventListener("touchmove", onTouchMove);
      root.removeEventListener("touchend", onTouchEnd);
      root.removeEventListener("touchcancel", onTouchEnd);
    };
  });

  $effect(() => {
    const root = scrollerEl;
    const count = pages.length;
    if (!root || count === 0) return;
    const observer = new IntersectionObserver(
      (entries) => {
        const next = new Set(mountedPages);
        let changed = false;
        for (const entry of entries) {
          const idx = Number((entry.target as HTMLElement).dataset.pageIdx);
          if (!Number.isFinite(idx)) continue;
          if (entry.isIntersecting) {
            for (let b = Math.max(0, idx - 2); b <= Math.min(count - 1, idx + 2); b++) {
              if (!next.has(b)) {
                next.add(b);
                changed = true;
              }
            }
          }
        }
        if (changed) mountedPages = next;
      },
      { root, rootMargin: "600px 0px" }
    );
    for (const el of root.querySelectorAll<HTMLElement>("[data-page-idx]")) {
      observer.observe(el);
    }
    return () => observer.disconnect();
  });

  function jumpToInternalLink(pageIdx: number, targetY: number) {
    const root = scrollerEl;
    if (!root || pageIdx < 0 || pageIdx >= pages.length) return;
    const next = new Set(mountedPages);
    for (let b = Math.max(0, pageIdx - 1); b <= Math.min(pages.length - 1, pageIdx + 1); b++) {
      next.add(b);
    }
    mountedPages = next;

    const pageEl = root.querySelector<HTMLElement>(`[data-page-idx="${pageIdx}"]`);
    if (pageEl) {
      const sz = pageSizes[pageIdx];
      const ph = sz && sz.height > 0 ? sz.height : 842;
      const rootRect = root.getBoundingClientRect();
      const pageRect = pageEl.getBoundingClientRect();
      const offsetWithinPage = (targetY / ph) * pageRect.height;
      const targetTop = root.scrollTop + (pageRect.top - rootRect.top) + offsetWithinPage - 28;
      root.scrollTo({ top: Math.max(0, targetTop), behavior: "smooth" });
    }

    if (highlightTimer) clearTimeout(highlightTimer);
    highlightTarget = { page: pageIdx, y: targetY };
    highlightTimer = setTimeout(() => {
      highlightTarget = null;
      highlightTimer = null;
    }, 1400);
  }

  function handleLinkClick(e: MouseEvent, link: TypstLink) {
    e.preventDefault();
    e.stopPropagation();
    if (link.url) {
      void openExternalUrl(link.url);
      return;
    }
    if (link.targetPage !== null) {
      jumpToInternalLink(link.targetPage, link.targetY ?? 0);
    }
  }

  onDestroy(() => {
    if (compileTimer) clearTimeout(compileTimer);
    if (highlightTimer) clearTimeout(highlightTimer);
  });

  let errorCount = $derived(
    diagnostics.filter((d) => d.severity === "error").length
  );
</script>

<div class="rn-typst-preview">
  <div class="rn-typst-toolbar">
    <span class="rn-typst-meta">
      {#if compiling}
        Compiling…
      {:else if pages.length > 0}
        {pages.length} {pages.length === 1 ? "page" : "pages"} · {compileMs} ms
      {:else}
        Typst preview
      {/if}
    </span>
    {#if errorCount > 0}
      <span class="rn-typst-diag-badge">{errorCount} {errorCount === 1 ? "error" : "errors"}</span>
    {/if}
    <div class="rn-typst-zoom">
      <button
        type="button"
        class="rn-icon-btn"
        title="Zoom out"
        onclick={() => (zoom = Math.max(50, zoom - 15))}
      >−</button>
      <button
        type="button"
        class="rn-typst-zoom-val"
        title="Reset zoom"
        onclick={() => (zoom = 100)}
      >{zoom}%</button>
      <button
        type="button"
        class="rn-icon-btn"
        title="Zoom in"
        onclick={() => (zoom = Math.min(200, zoom + 15))}
      >+</button>
      {#if onHidePreview}
        <button
          type="button"
          class="rn-typst-zoom-val"
          title="Hide preview"
          onclick={() => onHidePreview?.()}
        >Hide</button>
      {/if}
    </div>
  </div>

  <div class="rn-typst-scroller" bind:this={scrollerEl}>
    {#if pages.length === 0 && !compiling}
      <div class="rn-typst-empty">
        {errorCount > 0 ? "Fix errors in the terminal below to render Typst preview." : "Empty Typst document."}
      </div>
    {:else}
      <div class="rn-typst-pages" style={`--rn-typst-zoom: ${zoom / 100};`}>
        {#each pages as svg, idx (idx)}
          {@const sz = pageSizes[idx]}
          {@const ratio = sz && sz.height > 0 ? `${sz.width} / ${sz.height}` : "595 / 842"}
          <div
            class="rn-typst-page"
            data-page-idx={idx}
            style={`aspect-ratio: ${ratio};`}
          >
            {#if mountedPages.has(idx)}
              {@html svg}
              {@const pw = sz && sz.width > 0 ? sz.width : 595}
              {@const ph = sz && sz.height > 0 ? sz.height : 842}
              {@const spans = pageText[idx] ?? []}
              {@const links = pageLinks[idx] ?? []}
              {#if spans.length > 0}
                <div class="rn-typst-text-layer">
                  {#each spans as span, si (si)}
                    <span
                      style={`left:${(span.x / pw) * 100}%;top:${((span.y - span.size * 0.82) / ph) * 100}%;width:${(span.width / pw) * 100}%;font-size:calc(${((span.size / pw) * 720).toFixed(2)}px * var(--rn-typst-zoom, 1));`}
                    >{span.text}</span>
                  {/each}
                </div>
              {/if}
              {#if links.length > 0}
                <div class="rn-typst-link-layer">
                  {#each links as link, li (li)}
                    <a
                      class="rn-typst-link"
                      href={link.url ?? `#typst-page-${(link.targetPage ?? 0) + 1}`}
                      title={link.url ?? `Jump to page ${(link.targetPage ?? 0) + 1}`}
                      aria-label={link.url ?? `Jump to page ${(link.targetPage ?? 0) + 1}`}
                      style={`left:${(link.x / pw) * 100}%;top:${(link.y / ph) * 100}%;width:${(link.width / pw) * 100}%;height:${(link.height / ph) * 100}%;`}
                      onclick={(e) => handleLinkClick(e, link)}
                    ></a>
                  {/each}
                </div>
              {/if}
              {#if highlightTarget && highlightTarget.page === idx}
                <div
                  class="rn-typst-link-target"
                  style={`top:${(highlightTarget.y / ph) * 100}%;`}
                ></div>
              {/if}
            {:else}
              <div class="rn-typst-page-placeholder">Page {idx + 1}</div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>

  {#if compileError || diagnostics.length > 0 || outputLogs.length > 0}
    <div class="rn-typst-terminal" style={`height: ${terminalHeight}px;`}>
      <div
        class="rn-typst-terminal-resizer"
        role="separator"
        aria-orientation="horizontal"
        aria-label="Resize output panel"
        onpointerdown={startTerminalResize}
      ></div>
      <div class="rn-typst-terminal-head">
        <span>Output</span>
        <div class="rn-typst-terminal-actions">
          {#if errorCount > 0}
            <span class="rn-typst-diag-badge">{errorCount} {errorCount === 1 ? "error" : "errors"}</span>
          {/if}
          {#if outputLogs.length > 0}
            <button
              type="button"
              class="rn-typst-terminal-clear"
              onclick={() => (outputLogs = [])}
            >Clear</button>
          {/if}
        </div>
      </div>
      <div class="rn-typst-diag-list">
        {#each outputLogs as log, li (li)}
          <div
            class="rn-typst-log-item"
            class:is-error={log.stage === "error"}
            class:is-done={log.stage === "done"}
          >{log.message}</div>
        {/each}
        {#if compileError}
          <div class="rn-typst-diag-banner is-error">{compileError}</div>
        {:else}
          {#each diagnostics as diag, i (i)}
            <button
              type="button"
              class="rn-typst-diag-item"
              class:is-warning={diag.severity === "warning"}
              onclick={() => onJumpToLine?.(diag.line, diag.column)}
            >
              <span class="rn-typst-diag-loc">{diag.severity === "warning" ? "warn" : "err"} L{diag.line}:{diag.column}</span>
              <span class="rn-typst-diag-msg">{diag.message}</span>
            </button>
          {/each}
        {/if}
      </div>
    </div>
  {/if}
</div>
