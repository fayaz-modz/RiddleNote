<script lang="ts">
  import { onMount } from "svelte";
  import QRCode from "qrcode";
  import { Button } from "@ui-sdk/svelte/button";
  import {
    Dialog,
    DialogBackdrop,
    DialogClose,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import { Input } from "@ui-sdk/svelte/input";
  import {
    SegmentedControl,
    SegmentedControlIndicator,
    SegmentedControlItem,
  } from "@ui-sdk/svelte/segmented-control";
  import { Switch, SwitchThumb } from "@ui-sdk/svelte/switch";
  import {
    ArrowLeft,
    ArrowsClockwise,
    CaretRight,
    Check,
    Copy,
    Folder,
    FolderPlus,
    MagnifyingGlass,
    Palette,
    PencilSimple,
    ShieldCheck,
    SquaresFour,
    Trash,
    UploadSimple,
    X,
  } from "phosphor-svelte";
  import { configureSyncOnboarding } from "$lib/api/vault";
  import { AVATARS, avatarDataUrl, resolveAvatar } from "$lib/collab/avatars";
  import { collabStore, refreshCollabState } from "$lib/collab/collab.svelte";
  import { deleteVaultFontFile, uploadVaultFontFiles } from "$lib/styles/vaultFonts";
  import SharePanel from "./SharePanel.svelte";
  import type {
    AppConfig,
    LayoutPreset,
    VaultEntry,
    VaultFontEntry,
    VaultSettings,
  } from "$lib/types";

  interface Props {
    open: boolean;
    vaultPath: string;
    entries: VaultEntry[];
    vaultFonts?: VaultFontEntry[];
    vaultFontFamilies?: string[];
    settings: VaultSettings;
    config: AppConfig;
    onUpdateSettings: (next: VaultSettings) => void;
    onUpdateConfig: (next: AppConfig) => void;
    onReloadFonts?: () => Promise<void>;
    onSaveLayoutPreset: (name: string) => void;
    onApplyLayoutPreset: (preset: LayoutPreset) => void;
    onDeleteLayoutPreset: (name: string) => void;
    onOpenVaultManager?: () => void;
    mobile?: boolean;
    mobileSection?: string | null;
    onMobileSectionChange?: (section: string | null) => void;
  }

  let {
    open = $bindable(),
    vaultPath,
    entries,
    vaultFonts = [],
    vaultFontFamilies = [],
    settings,
    config,
    onUpdateSettings,
    onUpdateConfig,
    onReloadFonts,
    onSaveLayoutPreset,
    onApplyLayoutPreset,
    onDeleteLayoutPreset,
    onOpenVaultManager,
    mobile = false,
    mobileSection = null,
    onMobileSectionChange,
  }: Props = $props();

  let nodeIdCopied = $state(false);

  type SectionId = "appearance" | "editor" | "files" | "layout" | "security" | "sync";
  let activeSection = $state<SectionId>("appearance");
  let searchQuery = $state("");
  let presetName = $state("");
  const layoutPresets = $derived(settings.layoutPresets ?? []);

  let deviceName = $state("");
  let avatarId = $state("");
  let inviteTicket = $state("");
  let qrDataUrl = $state("");
  let fontFileInputEl = $state<HTMLInputElement | null>(null);
  let fontUploading = $state(false);
  let fontStatus = $state("");
  let fontError = $state("");

  $effect(() => {
    deviceName = config.sync.deviceName;
    avatarId =
      config.sync.avatarId || resolveAvatar(undefined, config.sync.localNodeId).id;
  });

  onMount(async () => {
    try {
      const payload = JSON.stringify({
        nodeId: config.sync.localNodeId,
        device: config.sync.deviceName,
        protocol: "riddlenote-iroh-v1",
      });
      qrDataUrl = await QRCode.toDataURL(payload, { width: 220, margin: 1 });
    } catch {
      qrDataUrl = "";
    }
  });

  const sections: Array<{ id: SectionId; label: string; keywords: string }> = [
    {
      id: "appearance",
      label: "Appearance",
      keywords: "theme color scheme dark light accent font size custom css",
    },
    {
      id: "editor",
      label: "Editor",
      keywords: "edit preview mode tab size properties frontmatter",
    },
    {
      id: "files",
      label: "Files & Links",
      keywords: "attachments folder delete confirm",
    },
    {
      id: "layout",
      label: "Layout presets",
      keywords: "layout panels dock tabs preset workspace save restore split",
    },
    {
      id: "security",
      label: "Security",
      keywords: "javascript js html script iframe sandbox security inline",
    },
    {
      id: "sync",
      label: "Sync & Devices",
      keywords: "iroh qr code pair device peer ticket",
    },
  ];

  let filteredSections = $derived(
    sections.filter((s) => {
      const q = searchQuery.trim().toLowerCase();
      if (!q) return true;
      return s.label.toLowerCase().includes(q) || s.keywords.includes(q);
    })
  );

  const displaySection = $derived<SectionId>(
    mobile && mobileSection
      ? ((sections.some((section) => section.id === mobileSection)
          ? mobileSection
          : "appearance") as SectionId)
      : activeSection
  );

  function patchSettings(partial: Partial<VaultSettings>) {
    onUpdateSettings({ ...settings, ...partial });
  }

  async function saveSyncConfig() {
    const next = await configureSyncOnboarding({
      enabled: true,
      deviceName,
      avatarId,
      inviteTicket: inviteTicket.trim() || undefined,
    });
    inviteTicket = "";
    onUpdateConfig(next);
    if (vaultPath) {
      await refreshCollabState(vaultPath, next.sync.deviceName, next.sync.avatarId);
    }
  }

  function formatFontBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  const fontPresetOptions = $derived.by(() => {
    const list = new Set<string>(["JetBrains Mono"]);
    for (const fam of vaultFontFamilies) list.add(fam);
    return Array.from(list);
  });

  const THEME_PRESETS: Array<{
    name: string;
    colorScheme: "system" | "light" | "dark";
    accentColor: string;
  }> = [
    { name: "Atelier", colorScheme: "system", accentColor: "#b45309" },
    { name: "Catppuccin Mocha", colorScheme: "dark", accentColor: "#cba6f7" },
    { name: "Catppuccin Latte", colorScheme: "light", accentColor: "#8839ef" },
    { name: "Dracula", colorScheme: "dark", accentColor: "#bd93f9" },
    { name: "Tokyo Night", colorScheme: "dark", accentColor: "#7aa2f7" },
    { name: "Nord", colorScheme: "dark", accentColor: "#88c0d0" },
    { name: "Gruvbox Dark", colorScheme: "dark", accentColor: "#fe8019" },
    { name: "Rosé Pine", colorScheme: "dark", accentColor: "#ebbcba" },
    { name: "One Dark", colorScheme: "dark", accentColor: "#61afef" },
    { name: "Solarized Light", colorScheme: "light", accentColor: "#268bd2" },
  ];

  function applyFontPreset(family: string) {
    const quoted = /\s/.test(family) ? `"${family}"` : family;
    patchSettings({
      fontFamily: `${quoted}, "JetBrains Mono", ui-monospace, monospace`,
    });
  }

  async function handleFontFilesSelected(files: FileList | null) {
    if (!files || files.length === 0 || !vaultPath) return;
    fontUploading = true;
    fontStatus = "";
    fontError = "";
    try {
      const { uploaded, skipped } = await uploadVaultFontFiles(vaultPath, files);
      await onReloadFonts?.();
      if (uploaded.length > 0) {
        fontStatus = `Uploaded ${uploaded.join(", ")} to .riddlenote/fonts/`;
      }
      if (skipped.length > 0) {
        fontError = `Unsupported file(s): ${skipped.join(", ")} (use .ttf, .otf, .woff, .woff2, or .css)`;
      }
    } catch (e) {
      fontError = `Upload failed: ${String(e)}`;
    } finally {
      fontUploading = false;
      if (fontFileInputEl) fontFileInputEl.value = "";
    }
  }

  async function removeVaultFont(entry: VaultFontEntry) {
    if (!vaultPath) return;
    fontStatus = "";
    fontError = "";
    try {
      await deleteVaultFontFile(vaultPath, entry.relPath);
      await onReloadFonts?.();
      fontStatus = `Removed ${entry.name}`;
    } catch (e) {
      fontError = `Could not remove ${entry.name}: ${String(e)}`;
    }
  }
</script>

{#snippet sectionIcon(id: SectionId)}
  {#if id === "appearance"}
    <Palette size={15} />
  {:else if id === "editor"}
    <PencilSimple size={15} />
  {:else if id === "files"}
    <Folder size={15} />
  {:else if id === "layout"}
    <SquaresFour size={15} />
  {:else if id === "security"}
    <ShieldCheck size={15} />
  {:else}
    <ArrowsClockwise size={15} />
  {/if}
{/snippet}

<Dialog bind:open>
  <DialogBackdrop />
  <DialogContent class="rn-settings-dialog" aria-label="Vault Settings">
    {#if mobile && !mobileSection}
      <div class="rn-settings-mobile-index">
        <header class="rn-settings-header">
          <DialogTitle>Settings</DialogTitle>
          <DialogClose class="rn-icon-btn" aria-label="Close settings">
            <X size={16} />
          </DialogClose>
        </header>
        <div class="rn-settings-scroll">
          {#each sections as sec (sec.id)}
            <button
              type="button"
              class="rn-settings-index-item"
              onclick={() => onMobileSectionChange?.(sec.id)}
            >
              <span class="rn-row">
                {@render sectionIcon(sec.id)}
                <span>{sec.label}</span>
              </span>
              <CaretRight size={14} />
            </button>
          {/each}
        </div>
      </div>
    {:else}
    <div class="rn-settings-shell">
      {#if !mobile}
      <aside class="rn-settings-nav">
        <div class="rn-settings-search">
          <MagnifyingGlass size={14} />
          <input
            class="rn-settings-search-input"
            placeholder="Search settings…"
            bind:value={searchQuery}
            aria-label="Search settings"
          />
        </div>

        <div class="rn-settings-nav-group">Options</div>
        {#each filteredSections as sec (sec.id)}
          <button
            type="button"
            class="rn-settings-nav-item"
            data-rn-active={activeSection === sec.id}
            onclick={() => (activeSection = sec.id)}
          >
            {@render sectionIcon(sec.id)}
            <span>{sec.label}</span>
          </button>
        {/each}
      </aside>
      {/if}

      <div class="rn-settings-body">
        <header class="rn-settings-header">
          <div class="rn-row">
            {#if mobile}
              <button
                type="button"
                class="rn-icon-btn"
                aria-label="Back to settings"
                title="Back"
                onclick={() => onMobileSectionChange?.(null)}
              >
                <ArrowLeft size={16} />
              </button>
            {/if}
            <div>
              <DialogTitle>
                {sections.find((s) => s.id === displaySection)?.label ?? "Settings"}
              </DialogTitle>
              <span class="rn-note-path">Synced via .riddlenote/settings.json</span>
            </div>
          </div>
          <DialogClose class="rn-icon-btn" aria-label="Close settings">
            <X size={16} />
          </DialogClose>
        </header>

        <div class="rn-settings-scroll">
          {#if displaySection === "appearance"}
            <div class="rn-settings-group">
              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Base color scheme</div>
                  <div class="rn-setting-desc">
                    Choose RiddleNote's default light or dark palette.
                  </div>
                </div>
                <SegmentedControl
                  aria-label="Color scheme"
                  value={settings.colorScheme}
                  onValueChange={(val) => {
                    if (val === "system" || val === "light" || val === "dark") {
                      patchSettings({ colorScheme: val });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="system">System</SegmentedControlItem>
                  <SegmentedControlItem value="light">Light</SegmentedControlItem>
                  <SegmentedControlItem value="dark">Dark</SegmentedControlItem>
                </SegmentedControl>
              </div>

              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Accent color</div>
                  <div class="rn-setting-desc">
                    Primary accent used across active states, links, and checkboxes.
                  </div>
                </div>
                <div class="rn-row">
                  <input
                    type="color"
                    class="rn-color-swatch"
                    aria-label="Accent color picker"
                    value={settings.accentColor}
                    oninput={(e) =>
                      patchSettings({
                        accentColor: (e.currentTarget as HTMLInputElement).value,
                      })
                    }
                  />
                  <code class="rn-mono">{settings.accentColor}</code>
                </div>
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div>
                  <div class="rn-setting-title">Theme presets</div>
                  <div class="rn-setting-desc">
                    Quick-apply popular color schemes and accent palettes.
                  </div>
                </div>
                <div class="rn-theme-preset-grid">
                  {#each THEME_PRESETS as preset (preset.name)}
                    {@const active =
                      settings.colorScheme === preset.colorScheme &&
                      settings.accentColor.toLowerCase() === preset.accentColor.toLowerCase()}
                    <button
                      type="button"
                      class="rn-theme-preset-btn"
                      class:is-active={active}
                      onclick={() =>
                        patchSettings({
                          colorScheme: preset.colorScheme,
                          accentColor: preset.accentColor,
                        })}
                    >
                      <span
                        class="rn-theme-preset-dot"
                        style={`background: ${preset.accentColor};`}
                      ></span>
                      <span>{preset.name}</span>
                    </button>
                  {/each}
                </div>
              </div>
            </div>

            <div class="rn-settings-group-title">Typography &amp; CSS</div>
            <div class="rn-settings-group">
              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">
                    Interface font size ({settings.uiFontSize}px)
                  </div>
                  <div class="rn-setting-desc">
                    Scales the app chrome, menus and sidebars.
                  </div>
                </div>
                <input
                  type="range"
                  min="12"
                  max="20"
                  step="1"
                  aria-label="Interface font size"
                  value={settings.uiFontSize}
                  oninput={(e) =>
                    patchSettings({
                      uiFontSize: Number((e.currentTarget as HTMLInputElement).value),
                    })
                  }
                />
              </div>

              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Note font size ({settings.fontSize}px)</div>
                  <div class="rn-setting-desc">
                    Controls editing and reading view font size.
                  </div>
                </div>
                <input
                  type="range"
                  min="12"
                  max="22"
                  step="1"
                  aria-label="Note font size"
                  value={settings.fontSize}
                  oninput={(e) =>
                    patchSettings({
                      fontSize: Number((e.currentTarget as HTMLInputElement).value),
                    })
                  }
                />
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div class="rn-row-between" style="flex-wrap: wrap; gap: 0.75rem;">
                  <div>
                    <div class="rn-setting-title">Font family</div>
                    <div class="rn-setting-desc">
                      Unified font stack for interface, editor, and preview.
                    </div>
                  </div>
                  <Input
                    style="max-width: 280px;"
                    value={settings.fontFamily}
                    onchange={(e) =>
                      patchSettings({
                        fontFamily: (e.currentTarget as HTMLInputElement).value,
                      })
                    }
                    aria-label="Font family"
                  />
                </div>
                {#if fontPresetOptions.length > 0}
                  <div class="rn-row" style="flex-wrap: wrap; gap: 0.35rem;">
                    {#each fontPresetOptions as family (family)}
                      <button
                        type="button"
                        class="rn-sel-btn"
                        onclick={() => applyFontPreset(family)}
                      >
                        {family}
                      </button>
                    {/each}
                  </div>
                {/if}
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div class="rn-row-between" style="flex-wrap: wrap; gap: 0.75rem;">
                  <div style="min-width: 0; flex: 1 1 180px;">
                    <div class="rn-setting-title">Vault fonts (.riddlenote/fonts/)</div>
                    <div class="rn-setting-desc">
                      Upload .ttf, .otf, .woff, .woff2 font files and .css stylesheets to load them across devices.
                    </div>
                  </div>
                  <input
                    bind:this={fontFileInputEl}
                    type="file"
                    multiple
                    accept=".ttf,.otf,.woff,.woff2,.css"
                    hidden
                    onchange={(e) =>
                      void handleFontFilesSelected((e.currentTarget as HTMLInputElement).files)
                    }
                  />
                  <Button
                    disabled={fontUploading}
                    onclick={() => fontFileInputEl?.click()}
                  >
                    <UploadSimple size={14} />
                    <span>{fontUploading ? "Uploading…" : "Upload fonts / CSS"}</span>
                  </Button>
                </div>

                {#if fontError}
                  <div class="rn-collab-alert is-error" style="margin-bottom: 0;">{fontError}</div>
                {/if}
                {#if fontStatus}
                  <div class="rn-collab-alert is-ok" style="margin-bottom: 0;">{fontStatus}</div>
                {/if}

                {#if vaultFonts.length > 0}
                  <div class="rn-font-files-list">
                    {#each vaultFonts as font (font.relPath)}
                      <div class="rn-font-file-row">
                        <span class="rn-font-file-name">{font.name}</span>
                        <span class="rn-font-file-meta">
                          {font.ext.toUpperCase()} • {formatFontBytes(font.size)}
                        </span>
                        <button
                          type="button"
                          class="rn-icon-btn"
                          title={`Delete ${font.name}`}
                          aria-label={`Delete ${font.name}`}
                          onclick={() => void removeVaultFont(font)}
                        >
                          <Trash size={13} />
                        </button>
                      </div>
                    {/each}
                  </div>
                {/if}
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div>
                  <div class="rn-setting-title">Custom CSS snippet (@layer rn-user)</div>
                  <div class="rn-setting-desc">
                    Applied above base, plugin, and theme layers. Syncs with your vault.
                  </div>
                </div>
                <textarea
                  class="rn-settings-css-box"
                  rows="4"
                  placeholder="/* e.g. .cm-rn-h1 &#123; color: var(--rn-accent); &#125; */"
                  value={settings.customCss}
                  onchange={(e) =>
                    patchSettings({
                      customCss: (e.currentTarget as HTMLTextAreaElement).value,
                    })
                  }
                ></textarea>
              </div>
            </div>
          {:else if displaySection === "editor"}
            <div class="rn-settings-group">
              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Default view mode</div>
                  <div class="rn-setting-desc">
                    Initial mode when opening notes (toggle anytime with Ctrl+E).
                  </div>
                </div>
                <SegmentedControl
                  aria-label="Default view mode"
                  value={settings.defaultViewMode}
                  onValueChange={(val) => {
                    if (val === "edit" || val === "preview") {
                      patchSettings({ defaultViewMode: val });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="edit">Live Edit</SegmentedControlItem>
                  <SegmentedControlItem value="preview">Preview</SegmentedControlItem>
                </SegmentedControl>
              </div>

              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Show document properties</div>
                  <div class="rn-setting-desc">
                    Display title and YAML frontmatter tags header above notes.
                  </div>
                </div>
                <Switch
                  checked={settings.showProperties}
                  onCheckedChange={(checked) =>
                    patchSettings({ showProperties: checked })
                  }
                  aria-label="Show document properties"
                >
                  <SwitchThumb />
                </Switch>
              </div>

              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Tab size</div>
                  <div class="rn-setting-desc">Spaces inserted on Tab key.</div>
                </div>
                <SegmentedControl
                  aria-label="Tab size"
                  value={String(settings.tabSize)}
                  onValueChange={(val) => {
                    if (val === "2" || val === "4") {
                      patchSettings({ tabSize: Number(val) });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="2">2 spaces</SegmentedControlItem>
                  <SegmentedControlItem value="4">4 spaces</SegmentedControlItem>
                </SegmentedControl>
              </div>
            </div>
          {:else if displaySection === "files"}
            <div class="rn-settings-group">
              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Confirm file deletion</div>
                  <div class="rn-setting-desc">
                    Prompt before permanently removing files or folders.
                  </div>
                </div>
                <Switch
                  checked={settings.confirmDelete}
                  onCheckedChange={(checked) =>
                    patchSettings({ confirmDelete: checked })
                  }
                  aria-label="Confirm file deletion"
                >
                  <SwitchThumb />
                </Switch>
              </div>

              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Attachments folder</div>
                  <div class="rn-setting-desc">
                    Vault-relative folder for embedded HTML, SVG, media, and PDFs.
                  </div>
                </div>
                <Input
                  style="max-width: 220px;"
                  value={settings.attachmentsFolder}
                  onchange={(e) =>
                    patchSettings({
                      attachmentsFolder: (e.currentTarget as HTMLInputElement).value,
                    })
                  }
                  aria-label="Attachments folder"
                />
              </div>

              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Pasted image location</div>
                  <div class="rn-setting-desc">
                    Save images pasted into a note next to the note or in the
                    attachments folder.
                  </div>
                </div>
                <SegmentedControl
                  value={settings.imagePasteLocation}
                  onValueChange={(val) => {
                    if (val === "attachments" || val === "same-folder") {
                      patchSettings({ imagePasteLocation: val });
                    }
                  }}
                >
                  <SegmentedControlIndicator />
                  <SegmentedControlItem value="same-folder">Note folder</SegmentedControlItem>
                  <SegmentedControlItem value="attachments">Attachments</SegmentedControlItem>
                </SegmentedControl>
              </div>
            </div>
          {:else if displaySection === "layout"}
            <div class="rn-settings-group">
              <div class="rn-setting-row rn-setting-col">
                <div>
                  <div class="rn-setting-title">Current layout</div>
                  <div class="rn-setting-desc">
                    Your working layout stays in browser storage for this vault, so
                    clearing the app cache resets it. Presets below are saved in the
                    vault (.riddlenote/settings.json) and sync with it.
                  </div>
                </div>
                <div class="rn-row" style="width: 100%;">
                  <Input
                    bind:value={presetName}
                    placeholder="Preset name"
                    aria-label="Layout preset name"
                  />
                  <Button
                    class="rn-button-accent"
                    onclick={() => {
                      if (!presetName.trim()) return;
                      onSaveLayoutPreset(presetName);
                      presetName = "";
                    }}
                  >
                    Save current layout
                  </Button>
                </div>
              </div>

              {#each layoutPresets as preset (preset.name)}
                <div class="rn-setting-row">
                  <div>
                    <div class="rn-setting-title">{preset.name}</div>
                    <div class="rn-setting-desc">
                      {preset.savedAt
                        ? new Date(preset.savedAt).toLocaleString()
                        : "Saved layout preset"}
                    </div>
                  </div>
                  <div class="rn-row">
                    <Button onclick={() => onApplyLayoutPreset(preset)}>Apply</Button>
                    <Button
                      class="rn-ctx-danger"
                      onclick={() => onDeleteLayoutPreset(preset.name)}
                    >
                      Delete
                    </Button>
                  </div>
                </div>
              {/each}
            </div>
          {:else if displaySection === "security"}
            <div class="rn-settings-group">
              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Enable JavaScript in notes</div>
                  <div class="rn-setting-desc">
                    Allow &lt;script&gt; tags, inline event handlers, and scripts inside embedded HTML attachments (![[file.html]]). Blocks with &lt;script&gt; or &lt;style&gt; run inside an isolated sandboxed iframe. Only enable for vaults you trust.
                  </div>
                </div>
                <Switch
                  aria-label="Enable JavaScript in notes"
                  checked={settings.allowInlineJs}
                  onCheckedChange={(checked) =>
                    patchSettings({ allowInlineJs: checked })
                  }
                >
                  <SwitchThumb />
                </Switch>
              </div>
            </div>
          {:else}
            <div class="rn-settings-group">
              <div class="rn-setting-row rn-setting-col">
                <div class="rn-qr-panel" style="width: 100%;">
                  <div class="rn-qr-box">
                    {#if qrDataUrl}
                      <img src={qrDataUrl} alt="Local Iroh Node QR Code" />
                    {:else}
                      <span class="rn-note-path">QR</span>
                    {/if}
                  </div>
                  <div style="display: flex; flex-direction: column; gap: 0.5rem; min-width: 0;">
                    <div class="rn-setting-title">Persistent Iroh Node ID</div>
                    <div class="rn-row" style="gap: 0.35rem; align-items: center;">
                      <code class="rn-mono" style="font-size: 0.74rem; word-break: break-all; flex: 1; min-width: 0;">
                        {collabStore.localNodeId || config.sync.localNodeId}
                      </code>
                      <button
                        type="button"
                        class="rn-icon-btn"
                        aria-label={nodeIdCopied ? "Copied Node ID" : "Copy Node ID"}
                        title={nodeIdCopied ? "Copied!" : "Copy Node ID"}
                        onclick={async () => {
                          const id = collabStore.localNodeId || config.sync.localNodeId;
                          if (!id) return;
                          try {
                            await navigator.clipboard.writeText(id);
                            nodeIdCopied = true;
                            setTimeout(() => (nodeIdCopied = false), 1500);
                          } catch {
                            // Ignore clipboard failure.
                          }
                        }}
                      >
                        {#if nodeIdCopied}
                          <Check size={14} />
                        {:else}
                          <Copy size={14} />
                        {/if}
                      </button>
                    </div>
                    <div class="rn-row">
                      <Input bind:value={deviceName} aria-label="Device name" />
                      <Button class="rn-button-accent" onclick={saveSyncConfig}>
                        Save
                      </Button>
                    </div>
                  </div>
                </div>
                <div class="rn-avatar-picker-block" style="width: 100%; margin-top: 0.4rem;">
                  <div class="rn-row-between">
                    <span class="rn-note-path">Your Avatar</span>
                    <img
                      class="rn-avatar-preview"
                      src={avatarDataUrl(avatarId, config.sync.localNodeId)}
                      alt="Selected avatar"
                    />
                  </div>
                  <div class="rn-avatar-grid" role="radiogroup" aria-label="Choose avatar">
                    {#each AVATARS as av (av.id)}
                      <button
                        type="button"
                        class="rn-avatar-choice"
                        class:is-selected={avatarId === av.id}
                        title={av.label}
                        aria-label={av.label}
                        aria-checked={avatarId === av.id}
                        role="radio"
                        onclick={() => {
                          avatarId = av.id;
                          void saveSyncConfig();
                        }}
                      >
                        <img src={avatarDataUrl(av.id)} alt={av.label} />
                      </button>
                    {/each}
                  </div>
                </div>
              </div>

              <div class="rn-setting-row rn-setting-col">
                <div class="rn-setting-title">Vault Sync</div>
                <div class="rn-share-embedded">
                  <SharePanel
                    {vaultPath}
                    {entries}
                    deviceName={config.sync.deviceName || "Peer"}
                    req={{ scope: "vault", targetPath: "" }}
                  />
                </div>
                {#if onOpenVaultManager}
                  <div class="rn-row" style="width: 100%; justify-content: flex-start;">
                    <Button onclick={() => onOpenVaultManager()}>
                      <FolderPlus size={14} />
                      <span>Other Vault / New Folder</span>
                    </Button>
                  </div>
                {/if}
              </div>

              {#if config.sync.pairedDevices.length > 0}
                <div class="rn-setting-row rn-setting-col">
                  <div class="rn-setting-title">
                    Paired devices ({config.sync.pairedDevices.length})
                  </div>
                  {#each config.sync.pairedDevices as dev (dev.id)}
                    <div class="rn-recent-item" style="width: 100%; cursor: default;">
                      <strong>{dev.name}</strong>
                      <span class="rn-recent-path">{dev.nodeId}</span>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        </div>
      </div>
    </div>
    {/if}
  </DialogContent>
</Dialog>
