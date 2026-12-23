import { Vim, vim } from "@replit/codemirror-vim";
import type { Extension } from "@codemirror/state";
import { pushPluginNotification } from "$lib/plugins/notifications.svelte";

let exRegistered = false;
let activeSaveHandler: (() => void) | null = null;

export function setVimSaveHandler(fn: (() => void) | null): void {
  activeSaveHandler = fn;
}

function ensureVimExCommands(): void {
  if (exRegistered) return;
  exRegistered = true;
  Vim.defineEx("write", "w", () => {
    activeSaveHandler?.();
    pushPluginNotification("vim", "Note saved.", { kind: "success", durationMs: 1800 });
  });
  Vim.defineEx("wq", "wq", () => {
    activeSaveHandler?.();
    pushPluginNotification(
      "vim",
      "Saved. To turn off Vim mode, press Ctrl+, (⌘,) → Editor → Vim mode.",
      { kind: "info", durationMs: 4200 }
    );
  });
  Vim.defineEx("quit", "q", () => {
    pushPluginNotification(
      "vim",
      "Vim mode is active. Press Ctrl+, (⌘,) → Editor → Vim mode to disable it.",
      { kind: "info", durationMs: 4200 }
    );
  });
}

export function createVimExtension(): Extension {
  ensureVimExCommands();
  return vim();
}
