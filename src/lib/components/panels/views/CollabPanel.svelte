<script lang="ts">
  import { Button } from "@ui-sdk/svelte/button";
  import {
    Drawer,
    DrawerBackdrop,
    DrawerContent,
    DrawerTitle,
  } from "@ui-sdk/svelte/drawer";
  import {
    Menu,
    MenuContent,
    MenuItem,
    MenuSeparator,
  } from "@ui-sdk/svelte/menu";
  import { MediaQuery } from "svelte/reactivity";
  import {
    ArrowsClockwise,
    CaretDown,
    CaretRight,
    Check,
    CheckCircle,
    FileText,
    Folder,
    FolderOpen,
    ShareNetwork,
    Trash,
    UserPlus,
    UsersThree,
    X,
  } from "phosphor-svelte";
  import {
    collabStore,
    deleteCollabShare,
    getPeerDisplayName,
    openShareDialog,
    respondCollabJoin,
    shareLocalRoot,
    syncCollabShare,
  } from "$lib/collab/collab.svelte";
  import CollabAvatarStack from "$lib/components/CollabAvatarStack.svelte";
  import { getDockContext } from "$lib/panels/context";
  import { clampFixedMenu } from "$lib/utils/clampMenu";
  import type { ShareEntry } from "$lib/types";

  const ctx = getDockContext();
  const narrowMq = new MediaQuery("(max-width: 768px)");

  let expanded = $state<Record<string, boolean>>({});
  let folderMenu = $state<{ x: number; y: number; share: ShareEntry } | null>(
    null
  );

  let sharedFolders = $derived(
    collabStore.shares.filter((s) => s.scope === "folder")
  );
  let pending = $derived(
    collabStore.pendingRequests.filter((r) => r.status === "pending")
  );
  let waitingJoins = $derived(
    collabStore.outgoingJoins.filter(
      (j) => j.status === "waiting" || j.status === "accepted"
    )
  );

  function formatCode(code: string): string {
    const clean = (code || "").toUpperCase();
    return clean.length > 3 ? `${clean.slice(0, 3)}-${clean.slice(3)}` : clean;
  }

  function entriesInsideFolder(folderPath: string) {
    const clean = folderPath.replace(/^\/+|\/+$/g, "");
    return ctx.entries.filter(
      (e) =>
        !e.isDir &&
        (e.relPath === clean || e.relPath.startsWith(`${clean}/`))
    );
  }
</script>

<svelte:window onclick={() => (folderMenu = null)} />

<div class="rn-side-panel rn-collab-panel">
  <div class="rn-side-header">
    <div class="rn-row" style="justify-content: space-between; width: 100%;">
      <span class="rn-row">
        <UsersThree size={15} />
        <strong>Shared Folders</strong>
      </span>
      <div class="rn-row">
        <Button
          onclick={() =>
            openShareDialog({ scope: "vault", targetPath: "", initialTab: "join" })}
        >
          <UserPlus size={14} />
          <span>Join</span>
        </Button>
      </div>
    </div>
    {#if collabStore.status}
      <div class="rn-note-path">{collabStore.status}</div>
    {/if}
  </div>

  {#if pending.length > 0}
    <div class="rn-collab-section-title">Invitations</div>
    {#each pending as request (request.id)}
      <div class="rn-collab-request">
        <div class="rn-pair-code is-small">{formatCode(request.pairingCode)}</div>
        <div class="rn-collab-request-info">
          <strong>{request.requesterName || request.requesterNodeId.slice(0, 8)}</strong>
          <span class="rn-note-path">wants to join {request.shareName}</span>
        </div>
        <div class="rn-row">
          <Button
            class="rn-button-accent"
            onclick={() => void respondCollabJoin(ctx.vaultPath, request.id, true)}
          >
            <Check size={13} />
          </Button>
          <Button
            class="rn-btn-cancel"
            data-rn-variant="cancel"
            onclick={() => void respondCollabJoin(ctx.vaultPath, request.id, false)}
          >
            <X size={13} />
          </Button>
        </div>
      </div>
    {/each}
  {/if}

  {#if waitingJoins.length > 0}
    <div class="rn-collab-section-title">Pairing</div>
    {#each waitingJoins as join (join.shareId)}
      <button
        type="button"
        class="rn-collab-request is-button"
        onclick={() =>
          openShareDialog({
            scope: join.scope,
            targetPath: join.targetPath,
            initialTab: "scan",
            shareId: join.shareId,
          })}
      >
        <div class="rn-pair-code is-small">{formatCode(join.pairingCode)}</div>
        <div class="rn-collab-request-info">
          <strong>{join.shareName}</strong>
          <span class="rn-note-path">
            {join.status === "accepted" ? "Approved - choose a folder" : "Waiting for approval"}
          </span>
        </div>
        {#if join.status === "accepted"}
          <CheckCircle size={15} />
        {/if}
      </button>
    {/each}
  {/if}

  {#if sharedFolders.length === 0}
    <div class="rn-side-empty">
      <p>No shared folders yet.</p>
      <p class="rn-note-path">
        Right-click any folder in Files to share it with friends or devices.
      </p>
    </div>
  {:else}
    <div class="rn-collab-folder-list">
      {#each sharedFolders as share (share.id)}
        {@const isOpen = !!expanded[share.id]}
        {@const localRoot = shareLocalRoot(share)}
        {@const files = entriesInsideFolder(localRoot)}
        <div class="rn-collab-folder-item">
          <div
            class="rn-tree-item"
            role="button"
            tabindex="0"
            onclick={() => (expanded[share.id] = !isOpen)}
            onkeydown={(e) => {
              if (e.key === "Enter") expanded[share.id] = !isOpen;
            }}
            oncontextmenu={(e) => {
              e.preventDefault();
              folderMenu = { x: e.clientX, y: e.clientY, share };
            }}
          >
            <span class="rn-tree-icon">
              {#if isOpen}
                <CaretDown size={12} />
                <FolderOpen size={15} />
              {:else}
                <CaretRight size={12} />
                <Folder size={15} />
              {/if}
            </span>
            <span class="rn-tree-label">{localRoot || share.name}</span>
            <CollabAvatarStack {share} vaultPath={ctx.vaultPath} compact />
          </div>

          {#if isOpen}
            <div class="rn-collab-folder-files">
          {#each files as f (f.relPath)}
                <button
                  type="button"
                  class="rn-tree-item"
                  data-rn-active={ctx.activeNotePath === f.relPath}
                  onclick={() => ctx.openNote(f.relPath)}
                >
                  <span class="rn-tree-icon">
                    <FileText size={14} />
                  </span>
                  <span class="rn-tree-label">{f.name}</span>
                  <CollabAvatarStack {share} vaultPath={ctx.vaultPath} relPath={f.relPath} compact />
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  {#if collabStore.presence.length > 0}
    <div class="rn-collab-section-title">Live now</div>
    {#each collabStore.presence as peer (peer.senderId)}
      <div class="rn-collab-request">
        <span class="rn-live-dot"></span>
        <div class="rn-collab-request-info">
          <strong>{getPeerDisplayName(peer.senderId, peer.senderName)}</strong>
          <span class="rn-note-path">{peer.relPath || "browsing"}</span>
        </div>
      </div>
    {/each}
  {/if}
</div>

{#if narrowMq.current}
  <Drawer
    open={!!folderMenu}
    onOpenChange={(open) => {
      if (!open) folderMenu = null;
    }}
  >
    <DrawerBackdrop />
    <DrawerContent class="rn-ui-drawer-sheet">
      {#if folderMenu}
        {@const fm = folderMenu}
        <div data-slot="grip" aria-hidden="true"></div>
        <DrawerTitle class="rn-ui-drawer-title">{fm.share.name}</DrawerTitle>
        <div class="rn-ui-drawer-body">
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              folderMenu = null;
              openShareDialog({
                scope: fm.share.scope,
                targetPath: fm.share.targetPath,
                shareId: fm.share.id,
              });
            }}
          >
            <ShareNetwork size={15} />
            <span>Manage devices / users</span>
          </button>
          <button
            type="button"
            class="rn-ctx-item"
            onclick={() => {
              folderMenu = null;
              void syncCollabShare(ctx.vaultPath, fm.share.id);
            }}
          >
            <ArrowsClockwise size={15} />
            <span>Sync now</span>
          </button>
          <div class="rn-ctx-sep"></div>
          <button
            type="button"
            class="rn-ctx-item rn-ctx-danger"
            onclick={() => {
              folderMenu = null;
              void deleteCollabShare(ctx.vaultPath, fm.share.id);
            }}
          >
            <Trash size={15} />
            <span>Stop sharing</span>
          </button>
        </div>
      {/if}
    </DrawerContent>
  </Drawer>
{:else if folderMenu}
  {@const fm = folderMenu}
  <Menu
    open={true}
    onOpenChange={(open) => {
      if (!open) folderMenu = null;
    }}
  >
    <MenuContent
      anchor={{ x: fm.x, y: fm.y }}
      class="rn-context-menu"
      style="width: 220px;"
    >
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => {
          openShareDialog({
            scope: fm.share.scope,
            targetPath: fm.share.targetPath,
            shareId: fm.share.id,
          });
        }}
      >
        <ShareNetwork size={15} />
        <span>Manage devices / users</span>
      </MenuItem>
      <MenuItem
        class="rn-ctx-item"
        onSelect={() => {
          void syncCollabShare(ctx.vaultPath, fm.share.id);
        }}
      >
        <ArrowsClockwise size={15} />
        <span>Sync now</span>
      </MenuItem>
      <MenuSeparator class="rn-ctx-sep" />
      <MenuItem
        class="rn-ctx-item rn-ctx-danger"
        onSelect={() => {
          void deleteCollabShare(ctx.vaultPath, fm.share.id);
        }}
      >
        <Trash size={15} />
        <span>Stop sharing</span>
      </MenuItem>
    </MenuContent>
  </Menu>
{/if}
