import { getCachedRender, hashContent, setCachedRender } from "./cache";
import { pluginManager } from "./manager.svelte";
import type { CodeBlockContext } from "./types";

/**
 * Lazily hydrates `.rn-plugin-block` elements inside a rendered markdown
 * container using cached `renderCodeBlock` output or interactive
 * `mountCodeBlock`. Returns a cleanup function that disposes mounted blocks
 * and releases plugin leases immediately.
 */
export function hydratePluginBlocks(
  root: HTMLElement,
  opts: {
    vaultPath: string;
    relPath: string;
    theme: "light" | "dark";
    allowInlineJs?: boolean;
  }
): () => void {
  const nodes = Array.from(
    root.querySelectorAll<HTMLElement>(".rn-plugin-block[data-rn-plugin-id]")
  );
  if (nodes.length === 0) return () => {};

  const controller = new AbortController();
  const disposers: Array<() => void> = [];

  for (const node of nodes) {
    const pluginId = node.dataset.rnPluginId ?? "";
    const lang = node.dataset.rnPluginLang ?? "";
    const rawBody = node.dataset.rnRawBody ?? "";
    if (!pluginId || !pluginManager.isEnabled(pluginId)) continue;
    node.dataset.rnHydrated = "true";

    void (async () => {
      const contentHash = hashContent(`${lang}\n${rawBody}`);
      const cacheKey = {
        vaultPath: opts.vaultPath,
        pluginId,
        kind: "block" as const,
        target: lang,
        contentHash,
        theme: opts.theme,
      };
      const cached = await getCachedRender(cacheKey);
      if (cached && !controller.signal.aborted) {
        applyRenderedOutput(node, cached.kind, cached.content, cached.mime);
        return;
      }

      const lease = await pluginManager.acquire(pluginId);
      if (!lease || controller.signal.aborted) {
        lease?.release();
        return;
      }

      const ctx: CodeBlockContext = {
        name: lang,
        rawBody,
        relPath: opts.relPath,
        vaultPath: opts.vaultPath,
        contentHash,
        theme: opts.theme,
        allowInlineJs: Boolean(opts.allowInlineJs),
        settings: await lease.ctx.settings.load().catch(() => ({})),
        signal: controller.signal,
      };

      if (lease.module.mountCodeBlock) {
        try {
          node.replaceChildren();
          const stop = lease.module.mountCodeBlock(node, ctx);
          disposers.push(() => {
            try {
              stop?.();
            } catch {
              // Ignore plugin block cleanup errors
            }
            lease.release();
          });
        } catch {
          lease.release();
        }
        return;
      }

      if (lease.module.renderCodeBlock) {
        try {
          const out = await lease.module.renderCodeBlock(ctx);
          if (!controller.signal.aborted) {
            await setCachedRender({ ...cacheKey, output: out });
            applyRenderedOutput(node, out.kind, out.content, out.mime);
          }
        } catch {
          // Leave raw fallback block in place
        } finally {
          lease.release();
        }
        return;
      }

      lease.release();
    })();
  }

  return () => {
    controller.abort();
    for (const fn of disposers.splice(0)) fn();
  };
}

function applyRenderedOutput(
  node: HTMLElement,
  kind: "html" | "svg" | "image",
  content: string,
  mime?: string
): void {
  if (kind === "image") {
    const img = document.createElement("img");
    img.src = content.startsWith("data:") ? content : `data:${mime ?? "image/png"};base64,${content}`;
    img.style.maxWidth = "100%";
    node.replaceChildren(img);
    return;
  }
  node.innerHTML = content;
}
