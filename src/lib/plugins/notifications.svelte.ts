export type PluginNotificationKind = "info" | "success" | "warning" | "error";

export interface PluginNotificationOptions {
  title?: string;
  kind?: PluginNotificationKind;
  durationMs?: number;
  actionLabel?: string;
  onAction?: () => void;
}

export interface PluginNotificationItem {
  id: string;
  pluginId: string;
  message: string;
  title?: string;
  kind: PluginNotificationKind;
  actionLabel?: string;
  onAction?: () => void;
}

let seq = 0;
export const pluginNotifications = $state<PluginNotificationItem[]>([]);
const dismissTimers = new Map<string, ReturnType<typeof setTimeout>>();

export function dismissPluginNotification(id: string): void {
  const timer = dismissTimers.get(id);
  if (timer) {
    clearTimeout(timer);
    dismissTimers.delete(id);
  }
  const idx = pluginNotifications.findIndex((item) => item.id === id);
  if (idx >= 0) pluginNotifications.splice(idx, 1);
}

export function pushPluginNotification(
  pluginId: string,
  message: string,
  opts: PluginNotificationOptions = {}
): string {
  seq += 1;
  const id = `rn-note-${Date.now().toString(36)}-${seq.toString(36)}`;
  const item: PluginNotificationItem = {
    id,
    pluginId,
    message,
    title: opts.title,
    kind: opts.kind ?? "info",
    actionLabel: opts.actionLabel,
    onAction: opts.onAction,
  };
  pluginNotifications.push(item);
  const duration = opts.durationMs ?? 4500;
  if (duration > 0) {
    dismissTimers.set(
      id,
      setTimeout(() => dismissPluginNotification(id), duration)
    );
  }
  return id;
}
