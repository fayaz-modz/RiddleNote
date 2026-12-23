<script lang="ts">
  import NoteEditor from "$lib/components/NoteEditor.svelte";
  import { getDockContext } from "$lib/panels/context";
  import type { PluginContext } from "./types";

  interface Props {
    vaultPath: string;
    relPath: string;
    content: string;
    colorScheme: "light" | "dark";
    plugin: PluginContext;
    onChange: (next: string) => void;
    onSave: () => void;
  }

  let { vaultPath, relPath, content, colorScheme, onChange, onSave }: Props = $props();
  const ctx = getDockContext();
  const activeDoc = $derived(
    ctx.documents.find((doc) => doc.relPath === relPath) ?? null
  );
</script>

<NoteEditor
  {vaultPath}
  {relPath}
  {content}
  externalVersion={activeDoc?.externalVersion ?? 0}
  viewMode={ctx.viewMode}
  {colorScheme}
  showProperties={ctx.settings.showProperties}
  attachmentsFolder={ctx.settings.attachmentsFolder}
  imagePasteLocation={ctx.settings.imagePasteLocation}
  allowInlineJs={ctx.settings.allowInlineJs}
  deviceName={ctx.deviceName}
  vaultEntries={ctx.entries}
  vaultIndex={ctx.index}
  headingTarget={ctx.headingTarget}
  {onChange}
  onPendingEdit={(pending) => ctx.setTabPendingEdit(relPath, pending)}
  registerFlush={(flush) => ctx.registerEditorFlush(relPath, flush)}
  {onSave}
  onOpenWikilink={(target) => ctx.openWikilink(target, ctx.layout.focusedPaneId)}
  onRename={(nextTitle) => ctx.renameNoteTitle(relPath, nextTitle)}
  onToggleViewMode={() =>
    ctx.setViewMode(ctx.viewMode === "edit" ? "preview" : "edit")}
/>
