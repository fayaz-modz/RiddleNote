<script lang="ts">
  import { readVaultBinaryDataUrl, readVaultFile } from "$lib/api/vault";
  import { openImageLightbox } from "$lib/editor/imageLightbox.svelte";
  import {
    buildSandboxedHtmlSrcdoc,
    installIframeHeightListener,
    nextIframeId,
    registerIframeContext,
    resolveDomVaultAssets,
    resolveHtmlStringAssets,
    resolveVaultRelPath,
  } from "$lib/markdown/htmlUtils";
  import { renderMarkdownToHtml } from "$lib/markdown/renderer";
  import { extractNoteCssClasses } from "$lib/markdown/propertyTypes";

  interface Props {
    vaultPath: string;
    relPath?: string;
    content: string;
    allowInlineJs?: boolean;
    onOpenWikilink: (target: string) => void;
    onChange?: (next: string) => void;
  }

  let {
    vaultPath,
    relPath = "",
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
  let pdfDataUrl = $state("");
  let pdfError = $state("");
  let containerEl = $state<HTMLElement | null>(null);
  let parsed = $derived(
    isHtmlFile || isSvgFile || isPdfFile
      ? { frontmatter: [], html: "" }
      : renderMarkdownToHtml(content, { allowInlineJs })
  );

  $effect(() => {
    if (!isPdfFile || !vaultPath || !relPath) {
      pdfDataUrl = "";
      pdfError = "";
      return;
    }
    let cancelled = false;
    pdfError = "";
    void readVaultBinaryDataUrl(vaultPath, relPath)
      .then((url) => {
        if (!cancelled) pdfDataUrl = url;
      })
      .catch((err) => {
        if (!cancelled) pdfError = `Could not load PDF: ${String(err)}`;
      });
    return () => {
      cancelled = true;
    };
  });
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

    resolveDomVaultAssets(el, vp, relPath);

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

    const embeds = el.querySelectorAll<HTMLElement>("[data-rn-embed]");
    embeds.forEach(async (embedEl) => {
      const kind = embedEl.dataset.rnEmbed;
      const src = embedEl.dataset.rnSrc;
      const bodyEl = embedEl.querySelector<HTMLElement>(".rn-embed-body");
      if (!kind || !src || !bodyEl) return;

      try {
        if (kind === "html") {
          const resolvedSrc = resolveVaultRelPath(relPath, src) ?? src;
          const rawHtml = await readVaultFile(vp, resolvedSrc);
          const frameId = nextIframeId("rn-embed-frame");
          registerIframeContext(frameId, vp, resolvedSrc);
          const { srcdoc, hadBlockedJs } = buildSandboxedHtmlSrcdoc(
            rawHtml,
            jsEnabled,
            frameId
          );
          const finalDoc = jsEnabled
            ? srcdoc
            : await resolveHtmlStringAssets(srcdoc, vp, resolvedSrc);
          const iframe = document.createElement("iframe");
          iframe.setAttribute("sandbox", jsEnabled ? "allow-scripts" : "");
          iframe.setAttribute("data-rn-iframe-id", frameId);
          iframe.setAttribute("title", src);
          iframe.srcdoc = finalDoc;
          if (hadBlockedJs) {
            const notice = document.createElement("div");
            notice.className = "rn-js-blocked";
            notice.textContent = "JavaScript is disabled (enable in Settings → Security)";
            bodyEl.replaceChildren(notice, iframe);
          } else {
            bodyEl.replaceChildren(iframe);
          }
        } else if (kind === "svg") {
          const rawSvg = await readVaultFile(vp, src);
          bodyEl.innerHTML = rawSvg;
        } else if (kind === "image") {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const img = document.createElement("img");
          img.src = dataUrl;
          img.alt = src;
          bodyEl.replaceChildren(img);
        } else if (kind === "video") {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const video = document.createElement("video");
          video.src = dataUrl;
          video.controls = true;
          bodyEl.replaceChildren(video);
        } else if (kind === "audio") {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const audio = document.createElement("audio");
          audio.src = dataUrl;
          audio.controls = true;
          bodyEl.replaceChildren(audio);
        } else if (kind === "pdf") {
          const dataUrl = await readVaultBinaryDataUrl(vp, src);
          const frame = document.createElement("iframe");
          frame.src = dataUrl;
          frame.title = src;
          bodyEl.replaceChildren(frame);
        } else if (kind === "note") {
          const notePath = src.endsWith(".md") ? src : `${src}.md`;
          const rawMd = await readVaultFile(vp, notePath);
          const sub = renderMarkdownToHtml(rawMd);
          const div = document.createElement("div");
          div.style.padding = "0.75rem 1rem";
          div.innerHTML = sub.html;
          bodyEl.replaceChildren(div);
        }
      } catch (err) {
        bodyEl.textContent = `Could not load "${src}": ${String(err)}`;
      }
    });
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
        /^(\s*[-*]\s+)\[([ xX])\]/gm,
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

    if (target instanceof HTMLImageElement && target.src) {
      event.preventDefault();
      openImageLightbox(target.src, target.alt);
    }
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
    {#if pdfError}
      <div class="rn-collab-alert is-error" style="margin: 1rem;">{pdfError}</div>
    {:else if pdfDataUrl}
      <iframe
        class="rn-html-frame"
        title={relPath}
        src={pdfDataUrl}
      ></iframe>
    {:else}
      <div class="rn-note-path" style="padding: 1rem;">Loading PDF…</div>
    {/if}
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
  <div
    class={noteCssClasses ? `rn-preview-pane ${noteCssClasses}` : "rn-preview-pane"}
    onclick={handleContainerClick}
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
{/if}
