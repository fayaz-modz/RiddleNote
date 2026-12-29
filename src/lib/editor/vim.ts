import { Vim, vim } from "@replit/codemirror-vim";
import type { Extension } from "@codemirror/state";
import { drawSelection } from "@codemirror/view";
import { pushPluginNotification } from "$lib/plugins/notifications.svelte";

let exRegistered = false;
let activeSaveHandler: (() => void) | null = null;
let activeCloseHandler: (() => void) | null = null;

export function setVimSaveHandler(fn: (() => void) | null): void {
  activeSaveHandler = fn;
}

export function setVimCloseHandler(fn: (() => void) | null): void {
  activeCloseHandler = fn;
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
    activeCloseHandler?.();
  });
  Vim.defineEx("xit", "x", () => {
    activeSaveHandler?.();
    activeCloseHandler?.();
  });
  Vim.defineEx("quit", "q", () => {
    if (activeCloseHandler) {
      activeCloseHandler();
    } else {
      pushPluginNotification(
        "vim",
        "No close handler available for this view.",
        { kind: "info", durationMs: 2500 }
      );
    }
  });
}

export function createVimExtension(): Extension {
  ensureVimExCommands();
  return [vim(), drawSelection()];
}
