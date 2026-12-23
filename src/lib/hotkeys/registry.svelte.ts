import { untrack } from "svelte";
import type { EditorView } from "@codemirror/view";
import type { PluginManifest } from "$lib/plugins/types";

export type HotkeyScope = "global" | "editor" | `plugin:${string}`;
export type HotkeySource = "system" | "plugin";

export interface HotkeyRef {
  id: string;
  label: string;
  category: string;
  scope: HotkeyScope;
  contextLabel: string;
}

export interface HotkeyContextOption {
  id: HotkeyScope;
  label: string;
  count: number;
}

export interface HotkeyCommand {
  id: string;
  label: string;
  category: string;
  source: HotkeySource;
  scope: HotkeyScope;
  defaultHotkey?: string;
  pluginId?: string;
  pluginName?: string;
  keywords?: string;
  allowInInputs?: boolean;
  run: (ctx?: { editorView?: EditorView }) => void | boolean | Promise<void>;
}

export interface ResolvedHotkeyEntry extends HotkeyCommand {
  /** Human-readable context label ("Global", "Editor", or plugin name). */
  contextLabel: string;
  /** Effective active hotkey (empty string means unbound). */
  hotkey: string;
  /** Whether the user has set an explicit override (including unbinding to ""). */
  overridden: boolean;
  /** Duplicate bindings sharing the exact same key inside the exact same context. */
  conflicts: HotkeyRef[];
  /** Lower-precedence global bindings intentionally shadowed when this context is active. */
  overrides: HotkeyRef[];
  /** Higher-precedence scoped bindings that shadow this global binding inside their context. */
  overriddenBy: HotkeyRef[];
  /** True when a plugin's default key was skipped because the key was already taken in its scope. */
  defaultBlockedBy?: string;
}

const IS_MAC =
  typeof navigator !== "undefined" &&
  /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent);

const CODE_TO_KEY: Record<string, string> = {
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Space: "space",
  Enter: "enter",
  Escape: "escape",
  Tab: "tab",
  Backspace: "backspace",
  Delete: "delete",
  ArrowUp: "arrowup",
  ArrowDown: "arrowdown",
  ArrowLeft: "arrowleft",
  ArrowRight: "arrowright",
  Home: "home",
  End: "end",
  PageUp: "pageup",
  PageDown: "pagedown",
};

const DISPLAY_KEY: Record<string, string> = {
  "`": "`",
  ",": ",",
  ".": ".",
  "/": "/",
  "\\": "\\",
  space: "Space",
  enter: "Enter",
  escape: "Esc",
  tab: "Tab",
  backspace: "Backspace",
  delete: "Delete",
  arrowup: "↑",
  arrowdown: "↓",
  arrowleft: "←",
  arrowright: "→",
  home: "Home",
  end: "End",
  pageup: "PgUp",
  pagedown: "PgDn",
};

const MODIFIER_KEYS = new Set(["control", "shift", "alt", "meta", "mod", "cmd", "command", "ctrl", "option"]);

function normalizeKeyToken(raw: string): string {
  const lower = raw.trim().toLowerCase();
  if (lower === " ") return "space";
  if (lower === "esc") return "escape";
  if (lower === "del") return "delete";
  if (lower === "return") return "enter";
  if (lower === "up") return "arrowup";
  if (lower === "down") return "arrowdown";
  if (lower === "left") return "arrowleft";
  if (lower === "right") return "arrowright";
  if (lower === "plus") return "+";
  return lower;
}

export function normalizeHotkey(raw: string | undefined | null): string {
  if (!raw) return "";
  const trimmed = raw.trim();
  if (!trimmed) return "";
  const parts: string[] = [];
  let buf = "";
  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed[i];
    if (ch === "+" && buf.length > 0) {
      parts.push(buf);
      buf = "";
    } else {
      buf += ch;
    }
  }
  if (buf.length > 0) parts.push(buf);

  let mod = false;
  let ctrl = false;
  let alt = false;
  let shift = false;
  let key = "";

  for (const part of parts) {
    const token = normalizeKeyToken(part);
    if (token === "mod" || token === "cmdorctrl" || token === "commandorcontrol") {
      mod = true;
    } else if (token === "cmd" || token === "command" || token === "meta") {
      if (IS_MAC) mod = true;
      else ctrl = true;
    } else if (token === "ctrl" || token === "control") {
      if (IS_MAC) ctrl = true;
      else mod = true;
    } else if (token === "alt" || token === "option") {
      alt = true;
    } else if (token === "shift") {
      shift = true;
    } else if (token) {
      key = token;
    }
  }

  if (!key || MODIFIER_KEYS.has(key)) return "";
  const out: string[] = [];
  if (mod) out.push("mod");
  if (ctrl) out.push("ctrl");
  if (alt) out.push("alt");
  if (shift) out.push("shift");
  out.push(key);
  return out.join("+");
}

export function eventToHotkey(e: KeyboardEvent): string {
  let key = "";
  if (e.code?.startsWith("Key") && e.code.length === 4) {
    key = e.code.slice(3).toLowerCase();
  } else if (e.code?.startsWith("Digit") && e.code.length === 6) {
    key = e.code.slice(5);
  } else if (e.code && CODE_TO_KEY[e.code]) {
    key = CODE_TO_KEY[e.code];
  } else if (/^F\d{1,2}$/i.test(e.key)) {
    key = e.key.toLowerCase();
  } else {
    key = normalizeKeyToken(e.key);
  }
  if (!key || MODIFIER_KEYS.has(key)) return "";

  const out: string[] = [];
  const hasMod = IS_MAC ? e.metaKey : e.ctrlKey;
  const hasExtraCtrl = IS_MAC ? e.ctrlKey : false;
  if (hasMod) out.push("mod");
  if (hasExtraCtrl) out.push("ctrl");
  if (e.altKey) out.push("alt");
  if (e.shiftKey) out.push("shift");
  out.push(key);
  return out.join("+");
}

export function matchesHotkey(e: KeyboardEvent, combo: string): boolean {
  const norm = normalizeHotkey(combo);
  if (!norm) return false;
  return eventToHotkey(e) === norm;
}

export function formatHotkey(combo: string | undefined | null): string {
  const norm = normalizeHotkey(combo);
  if (!norm) return "";
  const parts = norm.split("+");
  const key = parts.pop()!;
  const labels = parts.map((p) => {
    if (p === "mod") return IS_MAC ? "⌘" : "Ctrl";
    if (p === "ctrl") return IS_MAC ? "⌃" : "Ctrl";
    if (p === "alt") return IS_MAC ? "⌥" : "Alt";
    if (p === "shift") return IS_MAC ? "⇧" : "Shift";
    return p;
  });
  const keyLabel = DISPLAY_KEY[key] ?? (key.length === 1 ? key.toUpperCase() : key.toUpperCase());
  return IS_MAC ? `${labels.join("")}${keyLabel}` : [...labels, keyLabel].join("+");
}

/** Convert normalized combo to a CodeMirror keymap string (e.g. "Mod-Shift-x"). */
export function hotkeyToCodeMirror(combo: string | undefined | null): string {
  const norm = normalizeHotkey(combo);
  if (!norm) return "";
  return norm
    .split("+")
    .map((p) => {
      if (p === "mod") return "Mod";
      if (p === "ctrl") return "Ctrl";
      if (p === "alt") return "Alt";
      if (p === "shift") return "Shift";
      if (p === "arrowup") return "ArrowUp";
      if (p === "arrowdown") return "ArrowDown";
      if (p === "arrowleft") return "ArrowLeft";
      if (p === "arrowright") return "ArrowRight";
      if (p === "space") return "Space";
      if (p === "enter") return "Enter";
      if (p === "escape") return "Escape";
      if (p === "backspace") return "Backspace";
      if (p === "delete") return "Delete";
      return p;
    })
    .join("-");
}

export function isTextInputTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return true;
  if (target.isContentEditable && !target.closest(".cm-editor")) return true;
  return false;
}

class HotkeyRegistry {
  private systemCommands = $state<HotkeyCommand[]>([]);
  private pluginRuntimeCommands = $state<HotkeyCommand[]>([]);
  overrides = $state<Record<string, string>>({});
  recording = $state(false);
  private openPluginViewHandler: ((pluginId: string, viewId: string) => void) | null = null;
  private activeEditorViewGetter: (() => EditorView | null) | null = null;
  private manifestProvider: (() => PluginManifest[]) | null = null;
  private pluginCommandRunner: ((pluginId: string, commandId: string) => void | Promise<void>) | null = null;

  setHostHandlers(opts: {
    openPluginView?: (pluginId: string, viewId: string) => void;
    getActiveEditorView?: () => EditorView | null;
    getEnabledManifests?: () => PluginManifest[];
    runPluginCommand?: (pluginId: string, commandId: string) => void | Promise<void>;
  }) {
    if (opts.openPluginView) this.openPluginViewHandler = opts.openPluginView;
    if (opts.getActiveEditorView) this.activeEditorViewGetter = opts.getActiveEditorView;
    if (opts.getEnabledManifests) this.manifestProvider = opts.getEnabledManifests;
    if (opts.runPluginCommand) this.pluginCommandRunner = opts.runPluginCommand;
  }

  setOverrides(next: Record<string, string> | undefined | null) {
    const clean: Record<string, string> = {};
    if (next && typeof next === "object") {
      for (const [id, combo] of Object.entries(next)) {
        clean[id] = combo ? normalizeHotkey(combo) : "";
      }
    }
    const prev = untrack(() => this.overrides);
    const prevKeys = Object.keys(prev);
    const nextKeys = Object.keys(clean);
    if (prevKeys.length === nextKeys.length && nextKeys.every((k) => prev[k] === clean[k])) {
      return;
    }
    this.overrides = clean;
  }

  registerSystem(defs: HotkeyCommand | HotkeyCommand[]): () => void {
    const list = Array.isArray(defs) ? defs : [defs];
    const ids = new Set(list.map((d) => d.id));
    untrack(() => {
      this.systemCommands = [...this.systemCommands.filter((c) => !ids.has(c.id)), ...list];
    });
    return () => {
      untrack(() => {
        this.systemCommands = this.systemCommands.filter((c) => !ids.has(c.id));
      });
    };
  }

  registerPlugin(def: HotkeyCommand): () => void {
    untrack(() => {
      this.pluginRuntimeCommands = [
        ...this.pluginRuntimeCommands.filter((c) => c.id !== def.id),
        def,
      ];
    });
    return () => {
      untrack(() => {
        this.pluginRuntimeCommands = this.pluginRuntimeCommands.filter((c) => c.id !== def.id);
      });
    };
  }

  clearPluginRuntime(pluginId: string): void {
    untrack(() => {
      this.pluginRuntimeCommands = this.pluginRuntimeCommands.filter(
        (c) => c.pluginId !== pluginId
      );
    });
  }

  private getManifestCommands(): HotkeyCommand[] {
    const out: HotkeyCommand[] = [];
    const runtimeIds = new Set(this.pluginRuntimeCommands.map((c) => c.id));
    for (const m of this.manifestProvider?.() ?? []) {
      for (const cmd of m.commands ?? []) {
        const id = `plugin:${m.id}:${cmd.id}`;
        if (runtimeIds.has(id)) continue;
        const scope: HotkeyScope =
          cmd.scope === "self" ? `plugin:${m.id}` : (cmd.scope ?? "global");
        out.push({
          id,
          label: cmd.label,
          category: cmd.category ?? `Plugin: ${m.name}`,
          source: "plugin",
          scope,
          defaultHotkey: normalizeHotkey(cmd.shortcut) || undefined,
          pluginId: m.id,
          pluginName: m.name,
          keywords: cmd.keywords,
          run: () => this.pluginCommandRunner?.(m.id, cmd.id),
        });
      }
      for (const view of m.views ?? []) {
        const id = `plugin-view:${m.id}:${view.id}`;
        if (runtimeIds.has(id)) continue;
        out.push({
          id,
          label: `Open ${view.title}`,
          category: `Plugin: ${m.name}`,
          source: "plugin",
          scope: "global",
          defaultHotkey: normalizeHotkey(view.shortcut) || undefined,
          pluginId: m.id,
          pluginName: m.name,
          keywords: view.keywords,
          run: () => {
            this.openPluginViewHandler?.(m.id, view.id);
          },
        });
      }
    }
    return out;
  }

  private formatContextLabel(scope: HotkeyScope, pluginName?: string): string {
    if (scope === "global") return "Global";
    if (scope === "editor") return "Editor";
    if (pluginName && scope === `plugin:${pluginName.toLowerCase()}`) return pluginName;
    const pid = scope.slice("plugin:".length);
    const manifest = (this.manifestProvider?.() ?? []).find((m) => m.id === pid);
    return manifest?.name ?? pluginName ?? pid;
  }

  private scopeClaimKey(scope: HotkeyScope, hotkey: string): string {
    return `${scope}::${hotkey}`;
  }

  allCommands = $derived.by<HotkeyCommand[]>(() => [
    ...this.systemCommands,
    ...this.pluginRuntimeCommands,
    ...this.getManifestCommands(),
  ]);

  resolved = $derived.by<ResolvedHotkeyEntry[]>(() => {
    const cmds = this.allCommands;
    const overrides = this.overrides;
    // Track claims per scope so scoped plugin contexts (e.g. Excalidraw)
    // can legitimately define their own overrides without blocking or colliding.
    const claimed = new Map<string, string>();
    const byId = new Map<string, { hotkey: string; overridden: boolean; defaultBlockedBy?: string }>();

    // Pass 1: explicit user overrides and system defaults claim keys first.
    for (const cmd of cmds) {
      if (Object.prototype.hasOwnProperty.call(overrides, cmd.id)) {
        const hk = normalizeHotkey(overrides[cmd.id]);
        byId.set(cmd.id, { hotkey: hk, overridden: true });
        if (hk) {
          const ck = this.scopeClaimKey(cmd.scope, hk);
          if (!claimed.has(ck)) claimed.set(ck, cmd.label);
        }
      } else if (cmd.source === "system") {
        const hk = normalizeHotkey(cmd.defaultHotkey);
        byId.set(cmd.id, { hotkey: hk, overridden: false });
        if (hk) {
          const ck = this.scopeClaimKey(cmd.scope, hk);
          if (!claimed.has(ck)) claimed.set(ck, cmd.label);
        }
      }
    }

    // Pass 2: plugin defaults auto-bind if unused in the same scope
    // (global plugin defaults also respect existing global/system claims).
    for (const cmd of cmds) {
      if (byId.has(cmd.id)) continue;
      const def = normalizeHotkey(cmd.defaultHotkey);
      const ck = def ? this.scopeClaimKey(cmd.scope, def) : "";
      if (def && !claimed.has(ck)) {
        claimed.set(ck, cmd.label);
        byId.set(cmd.id, { hotkey: def, overridden: false });
      } else {
        byId.set(cmd.id, {
          hotkey: "",
          overridden: false,
          defaultBlockedBy: def ? claimed.get(ck) : undefined,
        });
      }
    }

    const byKey = new Map<string, HotkeyCommand[]>();
    for (const cmd of cmds) {
      const hk = byId.get(cmd.id)?.hotkey ?? "";
      if (!hk) continue;
      let list = byKey.get(hk);
      if (!list) {
        list = [];
        byKey.set(hk, list);
      }
      list.push(cmd);
    }

    const toRef = (other: HotkeyCommand): HotkeyRef => ({
      id: other.id,
      label: other.label,
      category: other.category,
      scope: other.scope,
      contextLabel: this.formatContextLabel(other.scope, other.pluginName),
    });

    return cmds.map((cmd) => {
      const info = byId.get(cmd.id)!;
      const peers = info.hotkey ? byKey.get(info.hotkey) ?? [] : [];
      const conflicts = peers
        .filter((other) => other.id !== cmd.id && other.scope === cmd.scope)
        .map(toRef);
      const overridesList =
        cmd.scope !== "global"
          ? peers.filter((other) => other.id !== cmd.id && other.scope === "global").map(toRef)
          : [];
      const overriddenBy =
        cmd.scope === "global"
          ? peers.filter((other) => other.id !== cmd.id && other.scope !== "global").map(toRef)
          : [];
      return {
        ...cmd,
        contextLabel: this.formatContextLabel(cmd.scope, cmd.pluginName),
        hotkey: info.hotkey,
        overridden: info.overridden,
        conflicts,
        overrides: overridesList,
        overriddenBy,
        defaultBlockedBy: info.defaultBlockedBy,
      };
    });
  });

  contexts = $derived.by<HotkeyContextOption[]>(() => {
    const counts = new Map<HotkeyScope, { label: string; count: number }>();
    for (const entry of this.resolved) {
      const cur = counts.get(entry.scope);
      if (cur) cur.count += 1;
      else counts.set(entry.scope, { label: entry.contextLabel, count: 1 });
    }
    const order = (scope: HotkeyScope) => (scope === "global" ? 0 : scope === "editor" ? 1 : 2);
    return [...counts.entries()]
      .sort(([a], [b]) => order(a) - order(b) || a.localeCompare(b))
      .map(([id, v]) => ({ id, label: v.label, count: v.count }));
  });

  conflictCount = $derived(this.resolved.filter((e) => e.conflicts.length > 0).length);
  blockedDefaultCount = $derived(
    this.resolved.filter((e) => Boolean(e.defaultBlockedBy) && !e.hotkey).length
  );
  issueCount = $derived(this.conflictCount + this.blockedDefaultCount);

  findInScope(scope: HotkeyScope, combo: string, excludeId?: string): ResolvedHotkeyEntry[] {
    const norm = normalizeHotkey(combo);
    if (!norm) return [];
    return this.resolved.filter(
      (e) => e.scope === scope && e.hotkey === norm && e.id !== excludeId
    );
  }

  getHotkey(commandId: string): string {
    return this.resolved.find((c) => c.id === commandId)?.hotkey ?? "";
  }

  getEntry(commandId: string): ResolvedHotkeyEntry | undefined {
    return this.resolved.find((c) => c.id === commandId);
  }

  runById(commandId: string, ctx?: { editorView?: EditorView }): boolean {
    const cmd = this.allCommands.find((c) => c.id === commandId);
    if (!cmd) return false;
    const view = ctx?.editorView ?? this.activeEditorViewGetter?.() ?? undefined;
    if (cmd.scope === "editor" && !view) return false;
    const res = cmd.run({ editorView: view });
    return res !== false;
  }

  dispatchGlobal(event: KeyboardEvent): boolean {
    if (this.recording) return false;
    const pressed = eventToHotkey(event);
    if (!pressed) return false;
    const inInput = isTextInputTarget(event.target);
    const hasMod = pressed.startsWith("mod+") || pressed.startsWith("ctrl+") || pressed.startsWith("alt+");

    // Active plugin context overrides global shortcuts only while focused inside that plugin.
    const pluginEl =
      event.target instanceof Element ? event.target.closest("[data-rn-plugin-context]") : null;
    const pluginId = pluginEl?.getAttribute("data-rn-plugin-context") ?? "";
    const orderedScopes: HotkeyScope[] = pluginId
      ? [`plugin:${pluginId}`, "global"]
      : ["global"];

    for (const scope of orderedScopes) {
      const matches = this.resolved.filter((c) => c.scope === scope && c.hotkey === pressed);
      for (const entry of matches) {
        if (inInput && !entry.allowInInputs) continue;
        if (entry.id === "app:close-tab" && inInput) continue;
        if (!hasMod && inInput && !entry.allowInInputs) continue;
        const result = entry.run();
        if (result !== false) {
          event.preventDefault();
          event.stopPropagation();
          return true;
        }
      }
    }
    return false;
  }

  dispatchEditor(event: KeyboardEvent, view: EditorView): boolean {
    if (this.recording) return false;
    const pressed = eventToHotkey(event);
    if (!pressed) return false;
    const matches = this.resolved.filter((c) => c.scope === "editor" && c.hotkey === pressed);
    for (const entry of matches) {
      const result = entry.run({ editorView: view });
      if (result !== false) {
        event.preventDefault();
        event.stopPropagation();
        return true;
      }
    }
    return false;
  }
}

export const hotkeyRegistry = new HotkeyRegistry();
