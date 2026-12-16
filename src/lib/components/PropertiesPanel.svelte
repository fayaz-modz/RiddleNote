<script lang="ts">
  import { tick } from "svelte";
  import {
    CalendarBlank,
    CaretDown,
    CaretLeft,
    CaretRight,
    Check,
    CheckSquare,
    ClipboardText,
    Clock,
    Copy,
    Hash,
    Info,
    ListBullets,
    Plus,
    Scissors,
    Tag,
    TextAlignLeft,
    Trash,
    X,
  } from "phosphor-svelte";
  import {
    BUILTIN_PROPERTY_SUGGESTIONS,
    convertValueForType,
    formatListValue,
    inferPropertyType,
    loadVaultPropertyTypes,
    parseListValue,
    PROPERTY_TYPE_OPTIONS,
    saveVaultPropertyTypes,
    type PropertyType,
  } from "$lib/markdown/propertyTypes";
  import type { VaultIndex } from "$lib/markdown/vaultIndex.svelte";
  import { clampAbsoluteMenu, clampFixedMenu } from "$lib/utils/clampMenu";
  import { readClipboardText } from "$lib/utils/clipboard";

  interface Props {
    vaultPath: string;
    entries: Array<{ key: string; value: string }>;
    isPreview: boolean;
    isMobile: boolean;
    vaultIndex?: VaultIndex;
    onUpdateEntries: (next: Array<{ key: string; value: string }>) => void;
    onExitToEditor?: () => void;
  }

  let {
    vaultPath,
    entries,
    isPreview,
    isMobile,
    vaultIndex,
    onUpdateEntries,
    onExitToEditor,
  }: Props = $props();

  let panelEl = $state<HTMLElement | null>(null);
  let propsCollapsed = $state(false);

  function rowControls(row: HTMLElement): {
    key: HTMLElement | null;
    value: HTMLElement | null;
  } {
    if (row.classList.contains("is-adding")) {
      return {
        key: row.querySelector<HTMLElement>(".rn-prop-key-input"),
        value: null,
      };
    }
    return {
      key: row.querySelector<HTMLElement>(
        ".rn-prop-key-textarea, .rn-prop-key-button"
      ),
      value: row.querySelector<HTMLElement>(
        ".rn-prop-val-cell textarea, .rn-prop-val-cell input"
      ),
    };
  }

  function isTextEntry(el: HTMLElement | null): el is HTMLInputElement | HTMLTextAreaElement {
    if (el instanceof HTMLTextAreaElement) return true;
    if (!(el instanceof HTMLInputElement)) return false;
    return !["checkbox", "radio", "button", "date", "datetime-local", "file"].includes(
      el.type
    );
  }

  function hasSelection(el: HTMLInputElement | HTMLTextAreaElement): boolean {
    try {
      return el.selectionStart !== el.selectionEnd;
    } catch {
      return false;
    }
  }

  function atStartOfText(el: HTMLInputElement | HTMLTextAreaElement): boolean {
    try {
      return el.selectionStart === 0 && el.selectionEnd === 0;
    } catch {
      return true;
    }
  }

  function atEndOfText(el: HTMLInputElement | HTMLTextAreaElement): boolean {
    try {
      return el.selectionStart === el.value.length && el.selectionEnd === el.value.length;
    } catch {
      return true;
    }
  }

  function caretOnFirstLine(el: HTMLInputElement | HTMLTextAreaElement): boolean {
    if (el instanceof HTMLInputElement) return true;
    try {
      const before = el.value.slice(0, el.selectionStart ?? 0);
      return !before.includes("\n");
    } catch {
      return true;
    }
  }

  function caretOnLastLine(el: HTMLInputElement | HTMLTextAreaElement): boolean {
    if (el instanceof HTMLInputElement) return true;
    try {
      const after = el.value.slice(el.selectionEnd ?? el.value.length);
      return !after.includes("\n");
    } catch {
      return true;
    }
  }

  function focusControl(el: HTMLElement | null, caret: "start" | "end" = "end") {
    if (!el) return false;
    el.focus();
    if (isTextEntry(el)) {
      const pos = caret === "start" ? 0 : el.value.length;
      try {
        el.setSelectionRange(pos, pos);
      } catch {
        // Ignore inputs without text selection support.
      }
    }
    return true;
  }

  function handlePanelKeydown(event: KeyboardEvent) {
    if (
      event.defaultPrevented ||
      event.altKey ||
      event.ctrlKey ||
      event.metaKey ||
      event.shiftKey ||
      !panelEl
    ) {
      return;
    }
    const key = event.key;
    if (
      key !== "ArrowUp" &&
      key !== "ArrowDown" &&
      key !== "ArrowLeft" &&
      key !== "ArrowRight"
    ) {
      return;
    }
    const target = event.target as HTMLElement | null;
    if (!target || !panelEl.contains(target)) return;
    if (target.closest(".rn-prop-suggest-menu")) return;

    const row = target.closest<HTMLElement>(".rn-prop-row");
    if (!row) return;
    if (row.classList.contains("is-adding")) {
      if (
        key === "ArrowDown" &&
        !(target instanceof HTMLInputElement && hasSelection(target))
      ) {
        event.preventDefault();
        onExitToEditor?.();
      }
      return;
    }

    const rows = Array.from(
      panelEl.querySelectorAll<HTMLElement>(".rn-prop-row:not(.is-adding)")
    );
    const rowIndex = rows.indexOf(row);
    if (rowIndex < 0) return;
    const controls = rowControls(row);
    const isValueCell = Boolean(target.closest(".rn-prop-val-cell"));
    const isKeyControl =
      target === controls.key || Boolean(controls.key?.contains(target));
    const isValueControl =
      target === controls.value || Boolean(controls.value?.contains(target));
    const column: "key" | "value" = isValueCell || isValueControl ? "value" : "key";

    if (key === "ArrowUp" || key === "ArrowDown") {
      const active = isKeyControl || isValueControl ? target : null;
      if (active && isTextEntry(active)) {
        if (hasSelection(active)) return;
        if (key === "ArrowUp" && !caretOnFirstLine(active)) return;
        if (key === "ArrowDown" && !caretOnLastLine(active)) return;
      }
      if (key === "ArrowUp") {
        if (rowIndex === 0) return;
        const out = rowControls(rows[rowIndex - 1]);
        const dest = column === "value" ? out.value ?? out.key : out.key ?? out.value;
        if (dest) {
          event.preventDefault();
          focusControl(dest, "end");
        }
        return;
      }
      // ArrowDown: next row in the same column, or back into the note body.
      const nextRow = rows[rowIndex + 1];
      if (!nextRow) {
        event.preventDefault();
        onExitToEditor?.();
        return;
      }
      const out = rowControls(nextRow);
      const dest = column === "value" ? out.value ?? out.key : out.key ?? out.value;
      if (dest) {
        event.preventDefault();
        focusControl(dest, "end");
      }
      return;
    }

    // Left/Right move between a property key and its value, while leaving
    // normal caret movement inside text fields untouched.
    const active = isKeyControl || isValueControl ? target : null;
    if (active && isTextEntry(active)) {
      if (hasSelection(active)) return;
      if (key === "ArrowLeft" && !atStartOfText(active)) return;
      if (key === "ArrowRight" && !atEndOfText(active)) return;
    } else if (key === "ArrowLeft" || key === "ArrowRight") {
      // Non-text controls (checkbox, date, buttons) don't have caret boundaries;
      // still leave native date/checkbox interactions alone.
      if (target instanceof HTMLInputElement && target.type !== "number") return;
    }

    if (key === "ArrowLeft" && column === "value") {
      if (controls.key) {
        event.preventDefault();
        focusControl(controls.key, "end");
      }
      return;
    }
    if (key === "ArrowRight" && column === "key") {
      if (controls.value) {
        event.preventDefault();
        focusControl(controls.value, "start");
      }
    }
  }
  let typeOverrides = $state<Record<string, PropertyType>>({});
  $effect(() => {
    typeOverrides = loadVaultPropertyTypes(vaultPath);
  });

  function getPropType(key: string, value: string): PropertyType {
    const lower = key.trim().toLowerCase();
    return typeOverrides[lower] ?? inferPropertyType(key, value);
  }

  function setPropType(key: string, value: string, nextType: PropertyType) {
    const lower = key.trim().toLowerCase();
    const nextOverrides = { ...typeOverrides, [lower]: nextType };
    typeOverrides = nextOverrides;
    saveVaultPropertyTypes(vaultPath, nextOverrides);

    const converted = convertValueForType(value, nextType);
    if (converted !== value) {
      updateValue(key, converted);
    }
  }

  function updateValue(key: string, nextValue: string) {
    onUpdateEntries(
      entries.map((e) => (e.key === key ? { key: e.key, value: nextValue } : e))
    );
  }

  function renameKey(oldKey: string, rawNewKey: string) {
    const newKey = rawNewKey.trim();
    if (!newKey || newKey.includes(":") || newKey === oldKey) return;
    const next = entries
      .filter(
        (e) => e.key === oldKey || e.key.toLowerCase() !== newKey.toLowerCase()
      )
      .map((e) => (e.key === oldKey ? { key: newKey, value: e.value } : e));
    onUpdateEntries(next);
  }

  function removeProperty(key: string) {
    onUpdateEntries(entries.filter((e) => e.key !== key));
  }

  function removeListItem(key: string, item: string) {
    const entry = entries.find((e) => e.key === key);
    if (!entry) return;
    const items = parseListValue(entry.value).filter((i) => i !== item);
    updateValue(key, items.length === 0 ? "[]" : formatListValue(items));
  }

  function addListItem(key: string, rawItem: string) {
    const item = rawItem.trim();
    if (!item) return;
    const entry = entries.find((e) => e.key === key);
    if (!entry) return;
    const items = parseListValue(entry.value);
    if (items.includes(item)) return;
    items.push(item);
    updateValue(key, formatListValue(items));
  }

  // Indexed key & value suggestions from VaultIndex
  let indexedPropertyGroups = $derived(vaultIndex ? vaultIndex.propertyGroups() : []);

  let allKeySuggestions = $derived.by(() => {
    const map = new Map<string, PropertyType>();
    for (const b of BUILTIN_PROPERTY_SUGGESTIONS) {
      map.set(b.key.toLowerCase(), b.defaultType);
    }
    for (const g of indexedPropertyGroups) {
      const lower = g.key.toLowerCase();
      if (!map.has(lower)) {
        const sampleVal = g.values[0]?.value ?? "";
        map.set(lower, getPropType(g.key, sampleVal));
      }
    }
    const existingKeys = new Set(entries.map((e) => e.key.toLowerCase()));
    const result: Array<{ key: string; type: PropertyType }> = [];
    for (const g of indexedPropertyGroups) {
      if (!existingKeys.has(g.key.toLowerCase())) {
        result.push({ key: g.key, type: map.get(g.key.toLowerCase()) ?? "text" });
      }
    }
    for (const b of BUILTIN_PROPERTY_SUGGESTIONS) {
      if (
        !existingKeys.has(b.key) &&
        !result.some((r) => r.key.toLowerCase() === b.key)
      ) {
        result.push({ key: b.key, type: b.defaultType });
      }
    }
    return result.sort((a, b) => a.key.localeCompare(b.key));
  });

  function getValueSuggestions(key: string, query: string, exclude: string[] = []): string[] {
    const lowerKey = key.trim().toLowerCase();
    const group = indexedPropertyGroups.find(
      (g) => g.key.toLowerCase() === lowerKey
    );
    if (!group) return [];
    const excluded = new Set(exclude.map((x) => x.toLowerCase()));
    const q = query.trim().toLowerCase();
    return group.values
      .map((v) => v.value)
      .filter((v) => v.trim().length > 0)
      .filter((v) => !excluded.has(v.toLowerCase()))
      .filter((v) => (!q ? true : v.toLowerCase().includes(q)))
      .slice(0, 12);
  }

  // Key editing state
  let editingKeyName = $state<string | null>(null);
  let draftKeyName = $state("");

  // Textarea auto-resize action
  function autoResize(node: HTMLTextAreaElement, _value: string) {
    const resize = () => {
      node.style.height = "auto";
      node.style.height = `${node.scrollHeight}px`;
    };
    resize();
    node.addEventListener("input", resize);
    return {
      update() {
        resize();
      },
      destroy() {
        node.removeEventListener("input", resize);
      },
    };
  }

  // Value & list suggestion popover state
  let activeSuggest = $state<
    | { kind: "value"; key: string; query: string }
    | { kind: "list"; key: string; query: string }
    | { kind: "addKey"; query: string }
    | null
  >(null);
  let suggestIndex = $state(0);
  let listDrafts = $state<Record<string, string>>({});

  let currentValueSuggestions = $derived.by(() => {
    const suggest = activeSuggest;
    if (!suggest) return [];
    if (suggest.kind === "value") {
      return getValueSuggestions(suggest.key, suggest.query);
    }
    if (suggest.kind === "list") {
      const entry = entries.find((e) => e.key === suggest.key);
      const existing = entry ? parseListValue(entry.value) : [];
      return getValueSuggestions(suggest.key, suggest.query, existing);
    }
    return [];
  });

  let currentKeySuggestions = $derived.by(() => {
    if (!activeSuggest || activeSuggest.kind !== "addKey") return [];
    const q = activeSuggest.query.trim().toLowerCase();
    return allKeySuggestions
      .filter((s) => (!q ? true : s.key.toLowerCase().includes(q)))
      .slice(0, 12);
  });

  // Add new property row
  let addingProp = $state(false);
  let newPropKey = $state("");
  let addKeyInputEl = $state<HTMLInputElement | null>(null);

  async function openAddProperty() {
    addingProp = true;
    newPropKey = "";
    activeSuggest = { kind: "addKey", query: "" };
    suggestIndex = 0;
    await tick();
    addKeyInputEl?.focus();
  }

  function commitAddProperty(chosenKey?: string, chosenType?: PropertyType) {
    const k = (chosenKey ?? newPropKey).trim();
    addingProp = false;
    newPropKey = "";
    activeSuggest = null;
    if (!k || k.includes(":")) return;
    const existing = entries.find((e) => e.key.toLowerCase() === k.toLowerCase());
    if (existing) return;

    const inferred = chosenType ?? getPropType(k, "");
    const initialVal =
      inferred === "list" || inferred === "tags"
        ? "[]"
        : inferred === "checkbox"
          ? "false"
          : "";
    if (chosenType) {
      const nextOverrides = { ...typeOverrides, [k.toLowerCase()]: chosenType };
      typeOverrides = nextOverrides;
      saveVaultPropertyTypes(vaultPath, nextOverrides);
    }
    onUpdateEntries([...entries, { key: k, value: initialVal }]);
  }

  // Context menu (desktop) / Bottom sheet (mobile) for property icon
  let propMenu = $state<{
    key: string;
    value: string;
    type: PropertyType;
    x: number;
    y: number;
  } | null>(null);
  let propMenuSubmenu = $state(false);
  let propFlyout = $state<{ left: number; top: number; maxHeight: number } | null>(null);
  let propFlyoutEl = $state<HTMLElement | null>(null);
  let propFlyoutCloseTimer: ReturnType<typeof setTimeout> | null = null;

  function cancelPropFlyoutClose() {
    if (propFlyoutCloseTimer) {
      clearTimeout(propFlyoutCloseTimer);
      propFlyoutCloseTimer = null;
    }
  }

  function schedulePropFlyoutClose() {
    cancelPropFlyoutClose();
    propFlyoutCloseTimer = setTimeout(() => {
      propMenuSubmenu = false;
      propFlyout = null;
      propFlyoutCloseTimer = null;
    }, 160);
  }

  /** Fixed-position flyout (like the editor context menu's): inside the
   *  scrolling/clamped menu box it would be clipped and scroll with it. */
  function openPropFlyout(anchorEl: HTMLElement) {
    cancelPropFlyoutClose();
    const rect = anchorEl.getBoundingClientRect();
    const margin = 8;
    const estWidth = 200;
    const spaceRight = window.innerWidth - rect.right - margin;
    const spaceLeft = rect.left - margin;
    const spaceBelow = window.innerHeight - rect.top - margin;
    const spaceAbove = rect.top - margin;
    propMenuSubmenu = true;
    propFlyout = {
      left: Math.max(
        margin,
        Math.min(
          spaceRight >= estWidth || spaceRight >= spaceLeft ? rect.right - 2 : rect.left - estWidth + 2,
          window.innerWidth - estWidth - margin
        )
      ),
      top: Math.max(margin, rect.top),
      maxHeight: Math.max(120, Math.max(spaceBelow, spaceAbove)),
    };
    requestAnimationFrame(() => {
      const el = propFlyoutEl;
      if (!el || !propMenuSubmenu) return;
      const size = el.getBoundingClientRect();
      const left =
        spaceRight >= size.width || spaceRight >= spaceLeft
          ? rect.right - 2
          : rect.left - size.width + 2;
      const top =
        spaceBelow >= size.height || spaceBelow >= spaceAbove
          ? rect.top
          : Math.max(margin, rect.bottom - size.height);
      propFlyout = {
        left: Math.max(margin, Math.min(left, window.innerWidth - size.width - margin)),
        top: Math.max(margin, Math.min(top, window.innerHeight - size.height - margin)),
        maxHeight: Math.max(120, Math.max(spaceBelow, spaceAbove)),
      };
    });
  }
  let sheetView = $state<"main" | "type">("main");

  function openPropMenu(
    event: MouseEvent,
    prop: { key: string; value: string },
    type: PropertyType
  ) {
    event.stopPropagation();
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const x = Math.min(rect.left, window.innerWidth - 220);
    const y = Math.min(rect.bottom + 4, window.innerHeight - 240);
    propMenu = { key: prop.key, value: prop.value, type, x, y };
    propMenuSubmenu = false;
    sheetView = "main";
  }

  function closePropMenu() {
    cancelPropFlyoutClose();
    propMenu = null;
    propMenuSubmenu = false;
    propFlyout = null;
    sheetView = "main";
  }

  let propMenuEl = $state<HTMLElement | null>(null);

  // Dismiss on any outside pointerdown / Escape (incl. opening another
  // surface's menu), so this menu never coexists with e.g. the editor's.
  $effect(() => {
    if (!propMenu) return;
    const onPointerDown = (e: PointerEvent) => {
      const t = e.target as Node | null;
      if (!t) return;
      if (propMenuEl?.contains(t) || propFlyoutEl?.contains(t)) return;
      closePropMenu();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closePropMenu();
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  });

  async function copyProp(key: string, value: string) {
    try {
      await navigator.clipboard.writeText(value ? `${key}: ${value}` : `${key}:`);
    } catch {
      // clipboard unavailable
    }
    closePropMenu();
  }

  async function cutProp(key: string, value: string) {
    await copyProp(key, value);
    removeProperty(key);
  }

  async function pasteIntoProp(key: string) {
    try {
      const text = ((await readClipboardText()) ?? "").trim();
      if (text) {
        const colon = text.indexOf(":");
        const val =
          colon > 0 && text.slice(0, colon).trim().toLowerCase() === key.toLowerCase()
            ? text.slice(colon + 1).trim()
            : text;
        updateValue(key, val);
      }
    } catch {
      // clipboard unavailable
    }
    closePropMenu();
  }

  $effect(() => {
    if (!propMenu || isMobile) return;
    const onOutside = () => closePropMenu();
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") closePropMenu();
    };
    window.addEventListener("click", onOutside);
    window.addEventListener("keydown", onEsc);
    return () => {
      window.removeEventListener("click", onOutside);
      window.removeEventListener("keydown", onEsc);
    };
  });
</script>

{#snippet propIcon(type: PropertyType, size = 14)}
  {#if type === "tags"}
    <Tag {size} />
  {:else if type === "list"}
    <ListBullets {size} />
  {:else if type === "date"}
    <CalendarBlank {size} />
  {:else if type === "datetime"}
    <Clock {size} />
  {:else if type === "checkbox"}
    <CheckSquare {size} />
  {:else if type === "number"}
    <Hash {size} />
  {:else}
    <TextAlignLeft {size} />
  {/if}
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="rn-properties-panel"
  data-rn-properties="true"
  bind:this={panelEl}
  onkeydown={handlePanelKeydown}
>
  <button
    type="button"
    class="rn-properties-heading"
    aria-expanded={!propsCollapsed}
    onclick={() => (propsCollapsed = !propsCollapsed)}
  >
    {#if propsCollapsed}
      <CaretRight size={13} />
    {:else}
      <CaretDown size={13} />
    {/if}
    <span>Properties</span>
    {#if propsCollapsed && entries.length > 0}
      <span class="rn-properties-count">{entries.length}</span>
    {/if}
  </button>

  {#if !propsCollapsed}
    <div class="rn-properties-list">
    {#each entries as prop (prop.key)}
      {@const propType = getPropType(prop.key, prop.value)}
      <div class="rn-prop-row" data-rn-prop={prop.key}>
        <div class="rn-prop-key-cell">
          <button
            type="button"
            class="rn-prop-icon-btn"
            title={`Property type: ${propType}`}
            aria-label={`Property options for ${prop.key}`}
            disabled={isPreview}
            onclick={(e) => openPropMenu(e, prop, propType)}
          >
            {@render propIcon(propType, 14)}
          </button>

          {#if !isPreview && editingKeyName === prop.key}
            <textarea
              rows="1"
              class="rn-prop-key-textarea"
              aria-label={`Property name ${prop.key}`}
              bind:value={draftKeyName}
              use:autoResize={draftKeyName}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  const next = draftKeyName;
                  editingKeyName = null;
                  renameKey(prop.key, next);
                } else if (e.key === "Escape") {
                  editingKeyName = null;
                }
              }}
              onblur={() => {
                const next = draftKeyName;
                editingKeyName = null;
                renameKey(prop.key, next);
              }}
            ></textarea>
          {:else if !isPreview}
            <button
              type="button"
              class="rn-prop-key-button"
              aria-label={`Rename property ${prop.key}`}
              onclick={() => {
                editingKeyName = prop.key;
                draftKeyName = prop.key;
              }}
            >
              {prop.key}
            </button>
          {:else}
            <span class="rn-prop-key-text">{prop.key}</span>
          {/if}
        </div>

        <div class="rn-prop-val-cell">
          {#if propType === "checkbox"}
            {@const checked = prop.value.trim().toLowerCase() === "true"}
            <label class="rn-prop-checkbox-wrap">
              <input
                type="checkbox"
                class="rn-prop-checkbox"
                checked={checked}
                disabled={isPreview}
                onchange={(e) =>
                  updateValue(prop.key, (e.currentTarget as HTMLInputElement).checked ? "true" : "false")
                }
              />
            </label>
          {:else if propType === "date"}
            {#if isPreview}
              <span class="rn-prop-value-text">{prop.value || ""}</span>
            {:else}
              <input
                type="date"
                class="rn-prop-native-input"
                aria-label={`Date value of ${prop.key}`}
                value={prop.value}
                onchange={(e) =>
                  updateValue(prop.key, (e.currentTarget as HTMLInputElement).value)
                }
              />
            {/if}
          {:else if propType === "datetime"}
            {#if isPreview}
              <span class="rn-prop-value-text">{prop.value || ""}</span>
            {:else}
              <input
                type="datetime-local"
                class="rn-prop-native-input"
                aria-label={`Date and time value of ${prop.key}`}
                value={prop.value}
                onchange={(e) =>
                  updateValue(prop.key, (e.currentTarget as HTMLInputElement).value)
                }
              />
            {/if}
          {:else if propType === "number"}
            {#if isPreview}
              <span class="rn-prop-value-text">{prop.value || ""}</span>
            {:else}
              <input
                type="number"
                step="any"
                class="rn-prop-native-input"
                placeholder="Empty"
                aria-label={`Numeric value of ${prop.key}`}
                value={prop.value}
                oninput={(e) =>
                  updateValue(prop.key, (e.currentTarget as HTMLInputElement).value)
                }
              />
            {/if}
          {:else if propType === "list" || propType === "tags"}
            {@const items = parseListValue(prop.value)}
            <div class="rn-prop-pills-wrap">
              {#each items as item (item)}
                <span class="rn-tag-pill">
                  <span>{item}</span>
                  {#if !isPreview}
                    <button
                      type="button"
                      class="rn-tag-remove"
                      aria-label={`Remove ${item} from ${prop.key}`}
                      onclick={() => removeListItem(prop.key, item)}
                    >
                      <X size={11} />
                    </button>
                  {/if}
                </span>
              {/each}
              {#if !isPreview}
                <div class="rn-prop-suggest-anchor">
                  <input
                    class="rn-prop-list-inline-input"
                    placeholder={items.length === 0 ? "Empty" : "+"}
                    aria-label={`Add item to ${prop.key}`}
                    value={listDrafts[prop.key] ?? ""}
                    onfocus={() => {
                      activeSuggest = {
                        kind: "list",
                        key: prop.key,
                        query: listDrafts[prop.key] ?? "",
                      };
                      suggestIndex = 0;
                    }}
                    oninput={(e) => {
                      const val = (e.currentTarget as HTMLInputElement).value;
                      listDrafts = { ...listDrafts, [prop.key]: val };
                      activeSuggest = { kind: "list", key: prop.key, query: val };
                      suggestIndex = 0;
                    }}
                    onkeydown={(e) => {
                      const suggestions = currentValueSuggestions;
                      if (e.key === "ArrowDown" && suggestions.length > 0) {
                        e.preventDefault();
                        suggestIndex = (suggestIndex + 1) % suggestions.length;
                      } else if (e.key === "ArrowUp" && suggestions.length > 0) {
                        e.preventDefault();
                        suggestIndex =
                          (suggestIndex - 1 + suggestions.length) % suggestions.length;
                      } else if (e.key === "Enter" || e.key === ",") {
                        e.preventDefault();
                        const draft = (listDrafts[prop.key] ?? "").trim();
                        const chosen =
                          activeSuggest?.kind === "list" &&
                          activeSuggest.key === prop.key &&
                          suggestions[suggestIndex] &&
                          draft === ""
                            ? suggestions[suggestIndex]
                            : draft;
                        if (chosen) {
                          addListItem(prop.key, chosen);
                          listDrafts = { ...listDrafts, [prop.key]: "" };
                          activeSuggest = { kind: "list", key: prop.key, query: "" };
                        }
                      } else if (
                        e.key === "Backspace" &&
                        !(listDrafts[prop.key] ?? "") &&
                        items.length > 0
                      ) {
                        removeListItem(prop.key, items[items.length - 1]);
                      } else if (e.key === "Escape") {
                        activeSuggest = null;
                      }
                    }}
                    onblur={() => {
                      const draft = (listDrafts[prop.key] ?? "").trim();
                      if (draft) {
                        addListItem(prop.key, draft);
                        listDrafts = { ...listDrafts, [prop.key]: "" };
                      }
                      if (
                        activeSuggest?.kind === "list" &&
                        activeSuggest.key === prop.key
                      ) {
                        activeSuggest = null;
                      }
                    }}
                  />
                  {#if activeSuggest?.kind === "list" && activeSuggest.key === prop.key && currentValueSuggestions.length > 0}
                    <div class="rn-prop-suggest-menu" role="listbox" use:clampAbsoluteMenu={currentValueSuggestions}>
                      {#each currentValueSuggestions as sug, idx (sug)}
                        <button
                          type="button"
                          class="rn-prop-suggest-item"
                          class:is-active={idx === suggestIndex}
                          onpointerdown={(e) => {
                            e.preventDefault();
                            addListItem(prop.key, sug);
                            listDrafts = { ...listDrafts, [prop.key]: "" };
                            activeSuggest = { kind: "list", key: prop.key, query: "" };
                            suggestIndex = 0;
                          }}
                        >
                          {@render propIcon(propType, 13)}
                          <span>{sug}</span>
                        </button>
                      {/each}
                    </div>
                  {/if}
                </div>
              {/if}
            </div>
          {:else}
            {#if isPreview}
              <span class="rn-prop-value-text">{prop.value}</span>
            {:else}
              <div class="rn-prop-suggest-anchor is-full">
                <textarea
                  rows="1"
                  class="rn-prop-textarea"
                  placeholder="Empty"
                  aria-label={`Value of ${prop.key}`}
                  value={prop.value}
                  use:autoResize={prop.value}
                  onfocus={() => {
                    activeSuggest = {
                      kind: "value",
                      key: prop.key,
                      query: prop.value,
                    };
                    suggestIndex = 0;
                  }}
                  oninput={(e) => {
                    const val = (e.currentTarget as HTMLTextAreaElement).value;
                    updateValue(prop.key, val);
                    activeSuggest = { kind: "value", key: prop.key, query: val };
                    suggestIndex = 0;
                  }}
                  onkeydown={(e) => {
                    const suggestions = currentValueSuggestions;
                    if (
                      activeSuggest?.kind === "value" &&
                      activeSuggest.key === prop.key &&
                      suggestions.length > 0
                    ) {
                      if (e.key === "ArrowDown") {
                        e.preventDefault();
                        suggestIndex = (suggestIndex + 1) % suggestions.length;
                      } else if (e.key === "ArrowUp") {
                        e.preventDefault();
                        suggestIndex =
                          (suggestIndex - 1 + suggestions.length) % suggestions.length;
                      } else if (e.key === "Enter" && !e.shiftKey) {
                        e.preventDefault();
                        updateValue(prop.key, suggestions[suggestIndex]);
                        activeSuggest = null;
                      } else if (e.key === "Escape") {
                        activeSuggest = null;
                      }
                    } else if (e.key === "Escape") {
                      (e.currentTarget as HTMLTextAreaElement).blur();
                    }
                  }}
                  onblur={() => {
                    if (
                      activeSuggest?.kind === "value" &&
                      activeSuggest.key === prop.key
                    ) {
                      activeSuggest = null;
                    }
                  }}
                ></textarea>
                {#if activeSuggest?.kind === "value" && activeSuggest.key === prop.key && currentValueSuggestions.length > 0}
                  <div class="rn-prop-suggest-menu" role="listbox" use:clampAbsoluteMenu={currentValueSuggestions}>
                    {#each currentValueSuggestions as sug, idx (sug)}
                      <button
                        type="button"
                        class="rn-prop-suggest-item"
                        class:is-active={idx === suggestIndex}
                        onpointerdown={(e) => {
                          e.preventDefault();
                          updateValue(prop.key, sug);
                          activeSuggest = null;
                        }}
                      >
                        {@render propIcon(propType, 13)}
                        <span>{sug}</span>
                      </button>
                    {/each}
                  </div>
                {/if}
              </div>
            {/if}
          {/if}
        </div>
      </div>
    {/each}
  </div>

  {#if !isPreview}
    {#if addingProp}
      <div class="rn-prop-row is-adding">
        <div class="rn-prop-key-cell">
          <span class="rn-prop-icon-btn is-static">
            <TextAlignLeft size={14} />
          </span>
          <div class="rn-prop-suggest-anchor is-full">
            <input
              class="rn-prop-key-input"
              placeholder="Property name"
              bind:value={newPropKey}
              bind:this={addKeyInputEl}
              onfocus={() => {
                activeSuggest = { kind: "addKey", query: newPropKey };
                suggestIndex = 0;
              }}
              oninput={() => {
                activeSuggest = { kind: "addKey", query: newPropKey };
                suggestIndex = 0;
              }}
              onkeydown={(e) => {
                const sugs = currentKeySuggestions;
                if (e.key === "ArrowDown" && sugs.length > 0) {
                  e.preventDefault();
                  suggestIndex = (suggestIndex + 1) % sugs.length;
                } else if (e.key === "ArrowUp" && sugs.length > 0) {
                  e.preventDefault();
                  suggestIndex = (suggestIndex - 1 + sugs.length) % sugs.length;
                } else if (e.key === "Enter") {
                  e.preventDefault();
                  if (sugs[suggestIndex] && !newPropKey.trim()) {
                    commitAddProperty(sugs[suggestIndex].key, sugs[suggestIndex].type);
                  } else {
                    commitAddProperty();
                  }
                } else if (e.key === "Escape") {
                  addingProp = false;
                  newPropKey = "";
                  activeSuggest = null;
                }
              }}
              onblur={() => {
                if (newPropKey.trim()) {
                  commitAddProperty();
                } else {
                  addingProp = false;
                  activeSuggest = null;
                }
              }}
            />
            {#if activeSuggest?.kind === "addKey" && currentKeySuggestions.length > 0}
              <div class="rn-prop-suggest-menu" role="listbox" use:clampAbsoluteMenu={currentKeySuggestions}>
                {#each currentKeySuggestions as sug, idx (sug.key)}
                  <button
                    type="button"
                    class="rn-prop-suggest-item"
                    class:is-active={idx === suggestIndex}
                    onpointerdown={(e) => {
                      e.preventDefault();
                      commitAddProperty(sug.key, sug.type);
                    }}
                  >
                    {@render propIcon(sug.type, 13)}
                    <span>{sug.key}</span>
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        </div>
        <div class="rn-prop-val-cell">
          <span class="rn-prop-value-empty">Enter key name…</span>
        </div>
      </div>
    {:else}
      <button type="button" class="rn-add-prop-btn" onclick={openAddProperty}>
        <Plus size={13} />
        <span>Add property</span>
      </button>
    {/if}
  {/if}
  {/if}
</div>

{#if propMenu && !isMobile}
  <div
    bind:this={propMenuEl}
    class="rn-context-menu rn-prop-menu"
    style={`left: ${propMenu.x}px; top: ${propMenu.y}px;`}
    use:clampFixedMenu={propMenu}
    role="menu"
    tabindex="-1"
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") closePropMenu();
    }}
  >
    <div
      class="rn-prop-submenu-wrap"
      role="none"
      onmouseenter={(e) => {
        cancelPropFlyoutClose();
        const btn = e.currentTarget.querySelector<HTMLElement>("button");
        if (btn) openPropFlyout(btn);
      }}
      onmouseleave={schedulePropFlyoutClose}
    >
      <button
        type="button"
        class="rn-ctx-item"
        class:is-open={propMenuSubmenu}
        onclick={(e) => openPropFlyout(e.currentTarget)}
      >
        <Info size={15} />
        <span>Property type</span>
        <CaretRight size={12} class="rn-ctx-chevron" />
      </button>
    </div>

    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => cutProp(propMenu!.key, propMenu!.value)}
    >
      <Scissors size={15} />
      <span>Cut</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => copyProp(propMenu!.key, propMenu!.value)}
    >
      <Copy size={15} />
      <span>Copy</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item"
      onclick={() => pasteIntoProp(propMenu!.key)}
    >
      <ClipboardText size={15} />
      <span>Paste</span>
    </button>

    <div class="rn-ctx-sep"></div>
    <button
      type="button"
      class="rn-ctx-item is-danger"
      onclick={() => {
        removeProperty(propMenu!.key);
        closePropMenu();
      }}
    >
      <Trash size={15} />
      <span>Remove</span>
    </button>
  </div>

  {#if propMenuSubmenu && propFlyout}
    <div
      bind:this={propFlyoutEl}
      class="rn-context-menu rn-prop-flyout"
      role="menu"
      tabindex="-1"
      style={`left: ${propFlyout.left}px; top: ${propFlyout.top}px; max-height: ${propFlyout.maxHeight}px;`}
      onmouseenter={cancelPropFlyoutClose}
      onmouseleave={schedulePropFlyoutClose}
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") schedulePropFlyoutClose();
      }}
    >
      {#each PROPERTY_TYPE_OPTIONS as opt (opt.type)}
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => {
            setPropType(propMenu!.key, propMenu!.value, opt.type);
            closePropMenu();
          }}
        >
          {@render propIcon(opt.type, 15)}
          <span>{opt.label}</span>
          {#if propMenu!.type === opt.type}
            <Check size={14} class="rn-ctx-chevron" />
          {/if}
        </button>
      {/each}
    </div>
  {/if}
{/if}

{#if propMenu && isMobile}
  <div
    class="rn-prop-sheet-backdrop"
    role="presentation"
    onclick={closePropMenu}
  >
    <div
      class="rn-prop-sheet"
      role="dialog"
      aria-label={`Options for ${propMenu.key}`}
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") closePropMenu();
      }}
    >
      <div class="rn-prop-sheet-handle"></div>
      <div class="rn-prop-sheet-header">
        {#if sheetView === "type"}
          <button
            type="button"
            class="rn-prop-sheet-back"
            onclick={() => (sheetView = "main")}
          >
            <CaretLeft size={16} />
            <span>Property type</span>
          </button>
        {:else}
          <span class="rn-prop-sheet-title">
            {@render propIcon(propMenu.type, 16)}
            <span>{propMenu.key}</span>
          </span>
        {/if}
      </div>

      {#if sheetView === "type"}
        <div class="rn-prop-sheet-list">
          {#each PROPERTY_TYPE_OPTIONS as opt (opt.type)}
            <button
              type="button"
              class="rn-prop-sheet-item"
              onclick={() => {
                setPropType(propMenu!.key, propMenu!.value, opt.type);
                closePropMenu();
              }}
            >
              {@render propIcon(opt.type, 17)}
              <span>{opt.label}</span>
              {#if propMenu.type === opt.type}
                <Check size={16} class="rn-ctx-chevron" />
              {/if}
            </button>
          {/each}
        </div>
      {:else}
        <div class="rn-prop-sheet-list">
          <button
            type="button"
            class="rn-prop-sheet-item"
            onclick={() => (sheetView = "type")}
          >
            <Info size={17} />
            <span>Property type</span>
            <CaretRight size={15} class="rn-ctx-chevron" />
          </button>
          <button
            type="button"
            class="rn-prop-sheet-item"
            onclick={() => cutProp(propMenu!.key, propMenu!.value)}
          >
            <Scissors size={17} />
            <span>Cut</span>
          </button>
          <button
            type="button"
            class="rn-prop-sheet-item"
            onclick={() => copyProp(propMenu!.key, propMenu!.value)}
          >
            <Copy size={17} />
            <span>Copy</span>
          </button>
          <button
            type="button"
            class="rn-prop-sheet-item"
            onclick={() => pasteIntoProp(propMenu!.key)}
          >
            <ClipboardText size={17} />
            <span>Paste</span>
          </button>
          <div class="rn-ctx-sep"></div>
          <button
            type="button"
            class="rn-prop-sheet-item is-danger"
            onclick={() => {
              removeProperty(propMenu!.key);
              closePropMenu();
            }}
          >
            <Trash size={17} />
            <span>Remove</span>
          </button>
        </div>
      {/if}
    </div>
  </div>
{/if}
