<script lang="ts">
  import { MediaQuery } from "svelte/reactivity";
  import {
    Drawer,
    DrawerBackdrop,
    DrawerContent,
    DrawerTitle,
  } from "@ui-sdk/svelte/drawer";
  import { Popover, PopoverContent } from "@ui-sdk/svelte/popover";
  import {
    ArrowsClockwise,
    Check,
    GearSix,
    PencilSimple,
    X,
  } from "phosphor-svelte";
  import { avatarDataUrl } from "$lib/collab/avatars";
  import {
    collabStore,
    getPeerAvatarId,
    getPeerDisplayName,
    openShareDialog,
    setPeerDisplayName,
    shareRelativePath,
    syncCollabShare,
  } from "$lib/collab/collab.svelte";
  import type { ShareEntry } from "$lib/types";

  interface Props {
    share: ShareEntry | null;
    vaultPath: string;
    relPath?: string;
    compact?: boolean;
  }

  let { share, vaultPath, relPath = "", compact = false }: Props = $props();

  const mobileQuery = new MediaQuery("(max-width: 768px)");
  const isMobile = $derived(mobileQuery.current);

  let menuOpen = $state(false);
  let editingNodeId = $state<string | null>(null);
  let aliasDraft = $state("");
  let menuAnchor = $state<{ left: number; top: number }>({ left: 8, top: 48 });
  let triggerEl = $state<HTMLButtonElement | null>(null);

  interface MemberView {
    nodeId: string;
    name: string;
    avatarUrl: string;
    active: boolean;
    editingFile: string;
  }

  let members = $derived.by((): MemberView[] => {
    if (!share) return [];
    const seen = new Map<string, string>();
    if (share.ownerNodeId && share.ownerNodeId !== collabStore.localNodeId) {
      seen.set(share.ownerNodeId, share.ownerName || "Owner");
    }
    for (const p of share.peers) {
      if (p.nodeId && p.nodeId !== collabStore.localNodeId) {
        seen.set(p.nodeId, p.name || "");
      }
    }
    const targetRel = relPath ? shareRelativePath(share, relPath) : "";
    const out: MemberView[] = [];
    for (const [nodeId, fallback] of seen) {
      const status = collabStore.peerStatuses.find((ps) => ps.nodeId === nodeId);
      const openFile = status?.openFiles?.[share.id] ?? "";
      const liveHere = targetRel
        ? collabStore.presence.some(
            (pr) =>
              pr.senderId === nodeId &&
              pr.shareId === share.id &&
              pr.relPath === targetRel
          )
        : false;
      const isOnline = Boolean(status?.online);
      const isActive = targetRel
        ? (isOnline && openFile === targetRel) || liveHere
        : isOnline;
      out.push({
        nodeId,
        name: getPeerDisplayName(nodeId, status?.name || fallback),
        avatarUrl: avatarDataUrl(getPeerAvatarId(nodeId), nodeId),
        active: isActive,
        editingFile: openFile,
      });
    }
    return out;
  });

  let activeMembers = $derived(members.filter((m) => m.active));
  let inactiveMembers = $derived(members.filter((m) => !m.active));

  let visibleActive = $derived.by(() => {
    if (activeMembers.length === 0) return [];
    if (compact) return [];
    if (isMobile) return activeMembers.slice(0, 1);
    return activeMembers.slice(0, 3);
  });

  let overflowLabel = $derived.by(() => {
    if (activeMembers.length === 0) return "";
    if (compact) {
      return activeMembers.length >= 10 ? "10+" : `${activeMembers.length}+`;
    }
    const hidden = activeMembers.length - visibleActive.length;
    if (hidden <= 0) return "";
    return hidden >= 10 ? "+10" : `+${hidden}`;
  });

  function toggleMenu(event: MouseEvent) {
    event.stopPropagation();
    if (menuOpen) {
      menuOpen = false;
      editingNodeId = null;
      return;
    }
    if (!isMobile && triggerEl) {
      const rect = triggerEl.getBoundingClientRect();
      const width = 290;
      menuAnchor = {
        left: Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8)),
        top: Math.min(rect.bottom + 6, window.innerHeight - 280),
      };
    }
    menuOpen = true;
  }

  function startRename(member: MemberView) {
    editingNodeId = member.nodeId;
    aliasDraft = member.name;
  }

  function commitRename(nodeId: string) {
    setPeerDisplayName(nodeId, aliasDraft);
    editingNodeId = null;
  }
</script>

<svelte:window
  onclick={() => {
    if (!isMobile && menuOpen) {
      menuOpen = false;
      editingNodeId = null;
    }
  }}
/>

{#if share && members.length > 0 && activeMembers.length > 0}
  <button
    bind:this={triggerEl}
    type="button"
    class="rn-avatar-stack-btn"
    title={`${activeMembers.length} active, ${inactiveMembers.length} inactive`}
    aria-label="Collaborators"
    onclick={toggleMenu}
  >
    {#each visibleActive as m (m.nodeId)}
      <span class="rn-avatar-item" title={m.name}>
        <img class="rn-avatar-img" src={m.avatarUrl} alt={m.name} />
        <span class="rn-avatar-status is-active"></span>
      </span>
    {/each}
    {#if overflowLabel}
      <span class="rn-avatar-overflow">{overflowLabel}</span>
    {/if}
  </button>
{/if}

{#snippet syncMenuBody()}
  <div class="rn-sync-menu-content">
    {#if activeMembers.length > 0}
      <div class="rn-collab-section-title">Active ({activeMembers.length})</div>
      {#each activeMembers as m (m.nodeId)}
        <div class="rn-sync-member-row">
          <span class="rn-avatar-item is-menu">
            <img class="rn-avatar-img" src={m.avatarUrl} alt={m.name} />
            <span class="rn-avatar-status is-active"></span>
          </span>
          <div class="rn-sync-member-info">
            {#if editingNodeId === m.nodeId}
              <div class="rn-row" style="gap: 0.25rem;">
                <input
                  type="text"
                  class="rn-inline-input"
                  bind:value={aliasDraft}
                  onkeydown={(e) => {
                    if (e.key === "Enter") commitRename(m.nodeId);
                    else if (e.key === "Escape") editingNodeId = null;
                  }}
                />
                <button
                  type="button"
                  class="rn-icon-btn"
                  aria-label="Save name"
                  onclick={() => commitRename(m.nodeId)}
                >
                  <Check size={13} />
                </button>
                <button
                  type="button"
                  class="rn-icon-btn"
                  aria-label="Cancel"
                  onclick={() => (editingNodeId = null)}
                >
                  <X size={13} />
                </button>
              </div>
            {:else}
              <div class="rn-sync-member-name">{m.name}</div>
              <div class="rn-note-path">
                {m.editingFile ? `Editing ${m.editingFile}` : "Online"}
              </div>
            {/if}
          </div>
          {#if editingNodeId !== m.nodeId}
            <button
              type="button"
              class="rn-icon-btn"
              title="Rename locally"
              aria-label="Rename locally"
              onclick={() => startRename(m)}
            >
              <PencilSimple size={13} />
            </button>
          {/if}
        </div>
      {/each}
    {/if}

    {#if inactiveMembers.length > 0}
      <div class="rn-collab-section-title">Inactive ({inactiveMembers.length})</div>
      {#each inactiveMembers as m (m.nodeId)}
        <div class="rn-sync-member-row is-inactive">
          <span class="rn-avatar-item is-menu">
            <img class="rn-avatar-img" src={m.avatarUrl} alt={m.name} />
            <span class="rn-avatar-status"></span>
          </span>
          <div class="rn-sync-member-info">
            {#if editingNodeId === m.nodeId}
              <div class="rn-row" style="gap: 0.25rem;">
                <input
                  type="text"
                  class="rn-inline-input"
                  bind:value={aliasDraft}
                  onkeydown={(e) => {
                    if (e.key === "Enter") commitRename(m.nodeId);
                    else if (e.key === "Escape") editingNodeId = null;
                  }}
                />
                <button
                  type="button"
                  class="rn-icon-btn"
                  aria-label="Save name"
                  onclick={() => commitRename(m.nodeId)}
                >
                  <Check size={13} />
                </button>
              </div>
            {:else}
              <div class="rn-sync-member-name">{m.name}</div>
              <div class="rn-note-path">Offline</div>
            {/if}
          </div>
          {#if editingNodeId !== m.nodeId}
            <button
              type="button"
              class="rn-icon-btn"
              title="Rename locally"
              aria-label="Rename locally"
              onclick={() => startRename(m)}
            >
              <PencilSimple size={13} />
            </button>
          {/if}
        </div>
      {/each}
    {/if}

    {#if share}
      <div class="rn-ctx-sep"></div>
      <div class="rn-row" style="gap: 0.35rem; padding: 0.25rem 0.15rem;">
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => {
            void syncCollabShare(vaultPath, share.id);
            menuOpen = false;
          }}
        >
          <ArrowsClockwise size={14} />
          <span>Sync now</span>
        </button>
        <button
          type="button"
          class="rn-ctx-item"
          onclick={() => {
            menuOpen = false;
            openShareDialog({
              scope: share.scope,
              targetPath: share.targetPath,
              shareId: share.id,
            });
          }}
        >
          <GearSix size={14} />
          <span>Share settings</span>
        </button>
      </div>
    {/if}
  </div>
{/snippet}

{#if isMobile}
  <Drawer
    bind:open={menuOpen}
    onOpenChange={(open) => {
      if (!open) editingNodeId = null;
    }}
  >
    <DrawerBackdrop />
    <DrawerContent class="rn-ui-drawer-sheet">
      <div data-slot="grip" aria-hidden="true"></div>
      <DrawerTitle class="rn-ui-drawer-title">
        {share?.name || "Sync & Members"}
      </DrawerTitle>
      <div class="rn-ui-drawer-body">
        {@render syncMenuBody()}
      </div>
    </DrawerContent>
  </Drawer>
{:else}
  <Popover
    bind:open={menuOpen}
    onOpenChange={(open) => {
      if (!open) editingNodeId = null;
    }}
  >
    <PopoverContent
      anchor={{ x: menuAnchor.left, y: menuAnchor.top }}
      side="bottom"
      align="end"
      sideOffset={6}
      class="rn-context-menu rn-sync-popover"
      style="width: 290px; max-height: 360px; overflow-y: auto;"
      aria-label={share?.name || "Sync & Members"}
    >
      {@render syncMenuBody()}
    </PopoverContent>
  </Popover>
{/if}
