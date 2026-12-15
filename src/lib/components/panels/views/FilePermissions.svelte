<script lang="ts">
  import { Button } from "@ui-sdk/svelte/button";
  import { Switch, SwitchThumb } from "@ui-sdk/svelte/switch";
  import { LockKey, ShareNetwork, UsersThree } from "phosphor-svelte";
  import {
    collabStore,
    findShareForPath,
    openShareDialog,
    saveCollabShare,
    shareLocalRoot,
  } from "$lib/collab/collab.svelte";
  import { getDockContext } from "$lib/panels/context";

  const ctx = getDockContext();
  const activePath = $derived(ctx.activeNotePath ?? "");
  const activeShare = $derived(activePath ? findShareForPath(activePath) : null);

  let scopedEntries = $derived.by(() => {
    if (!activeShare) return [];
    if (activeShare.scope === "vault") return ctx.entries;
    const target = shareLocalRoot(activeShare);
    return ctx.entries.filter(
      (e) => e.relPath === target || e.relPath.startsWith(`${target}/`)
    );
  });

  async function toggleShareMedia(checked: boolean) {
    if (!activeShare) return;
    await saveCollabShare(ctx.vaultPath, {
      ...activeShare,
      shareMedia: checked,
    });
  }

  async function togglePeerPath(nodeId: string, relPath: string) {
    if (!activeShare) return;
    await saveCollabShare(ctx.vaultPath, {
      ...activeShare,
      peers: activeShare.peers.map((p) => {
        if (p.nodeId !== nodeId) return p;
        const has = p.allowedPaths.includes(relPath);
        return {
          ...p,
          allowedPaths: has
            ? p.allowedPaths.filter((x) => x !== relPath)
            : [...p.allowedPaths, relPath],
        };
      }),
    });
  }
</script>

<div class="rn-side-panel rn-perm-panel">
  <div class="rn-side-header">
    <div class="rn-row" style="justify-content: space-between; width: 100%;">
      <span class="rn-row">
        <LockKey size={15} />
        <strong>File Permissions</strong>
      </span>
      {#if activePath}
        <Button
          onclick={() =>
            openShareDialog({
              scope: activeShare?.scope ?? "file",
              targetPath: activeShare?.targetPath ?? activePath,
              shareId: activeShare?.id,
            })}
        >
          <ShareNetwork size={14} />
          <span>{activeShare ? "Manage" : "Share"}</span>
        </Button>
      {/if}
    </div>
    {#if activePath}
      <div class="rn-note-path">{activePath}</div>
    {/if}
  </div>

  {#if !activePath}
    <div class="rn-side-empty">Open a note to manage its sharing permissions.</div>
  {:else if !activeShare}
    <div class="rn-side-empty">
      <p>This file is private (not shared).</p>
      <Button
        class="rn-btn-neutral"
        data-rn-variant="neutral"
        onclick={() =>
          openShareDialog({ scope: "file", targetPath: activePath })}
      >
        <ShareNetwork size={14} />
        <span>Share this file</span>
      </Button>
    </div>
  {:else}
    <div class="rn-perm-body">
      <div class="rn-perm-card">
        <div class="rn-row" style="justify-content: space-between; flex-wrap: wrap;">
          <div style="min-width: 0; flex: 1;">
            <div class="rn-setting-title">Scope: {activeShare.scope}</div>
            <div class="rn-note-path">{activeShare.targetPath || "Whole vault"}</div>
          </div>
          <span class="rn-prop-chip">
            <UsersThree size={12} />
            {activeShare.peers.length}
          </span>
        </div>
      </div>

      {#if activeShare.scope === "file"}
        <div class="rn-perm-card">
          <div class="rn-row" style="justify-content: space-between; flex-wrap: nowrap;">
            <div style="min-width: 0; flex: 1;">
              <div class="rn-setting-title">Share linked media</div>
              <div class="rn-setting-desc">
                Off: pasted images stay inline as base64.
              </div>
            </div>
            <Switch
              checked={activeShare.shareMedia}
              onCheckedChange={(c) => void toggleShareMedia(c)}
              aria-label="Share linked media"
            >
              <SwitchThumb />
            </Switch>
          </div>
        </div>
      {/if}

      {#if activeShare.peers.length === 0}
        <div class="rn-side-empty">
          No peers added yet. Use Share to invite via link, QR, or Iroh key.
        </div>
      {:else}
        {#each activeShare.peers as peer (peer.nodeId)}
          <div class="rn-perm-card">
            <div class="rn-row" style="justify-content: space-between; flex-wrap: wrap;">
              <strong style="min-width: 0; overflow-wrap: anywhere;">{peer.name}</strong>
              <span class="rn-prop-chip">{peer.role}</span>
            </div>
            <div class="rn-perm-checklist">
              {#each scopedEntries as entry (entry.relPath)}
                <label class="rn-perm-check-item">
                  <input
                    type="checkbox"
                    checked={peer.allowedPaths.includes(entry.relPath)}
                    onchange={() => void togglePeerPath(peer.nodeId, entry.relPath)}
                  />
                  <span>{entry.isDir ? `📁 ${entry.relPath}` : entry.relPath}</span>
                </label>
              {/each}
            </div>
          </div>
        {/each}
      {/if}
    </div>
  {/if}
</div>
