import { pluginManager } from "./manager.svelte";
import type { PluginEventName } from "./types";

/**
 * Emits a vault/app lifecycle event to enabled plugins that explicitly
 * declared interest in `manifest.events`. Plugins without a matching
 * subscription are never loaded.
 */
export async function emitPluginEvent(
  event: PluginEventName,
  payload: unknown
): Promise<void> {
  const subscribers = pluginManager
    .getEnabledManifests()
    .filter((m) => (m.events ?? []).includes(event));
  if (subscribers.length === 0) return;

  await Promise.allSettled(
    subscribers.map(async (manifest) => {
      const lease = await pluginManager.acquire(manifest.id);
      if (!lease) return;
      try {
        await lease.module.onEvent?.(event, payload, lease.ctx);
      } catch {
        // Isolate plugin event errors from host app flow
      } finally {
        lease.release();
      }
    })
  );
}
