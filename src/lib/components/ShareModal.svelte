<script lang="ts">
  import {
    Dialog,
    DialogBackdrop,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import { Check, Copy, X } from "phosphor-svelte";
  import { collabStore } from "$lib/collab/collab.svelte";
  import SharePanel from "./SharePanel.svelte";
  import type { AppConfig, VaultEntry } from "$lib/types";

  interface Props {
    vaultPath: string;
    entries: VaultEntry[];
    deviceName?: string;
    onClose: () => void;
    onSwitchVault?: (next: AppConfig) => void;
  }

  let { vaultPath, entries, deviceName = "Peer", onClose, onSwitchVault }: Props = $props();

  let open = $derived(collabStore.dialogRequest !== null);
  let req = $derived(collabStore.dialogRequest);
  let nodeIdCopied = $state(false);
  let panelRef = $state<SharePanel | null>(null);

  function closeModal() {
    panelRef?.stopScanner();
    onClose();
  }
</script>

<Dialog
  {open}
  onOpenChange={(next) => {
    if (!next) closeModal();
  }}
>
  <DialogBackdrop />
  <DialogContent class="rn-share-dialog" data-rn-modal="share" aria-label="Share & Collaborate">
    <header class="rn-settings-header rn-share-header">
      <div class="rn-share-header-left">
        <div class="rn-share-header-titles">
          <DialogTitle class="rn-share-title">
            {#if req?.initialTab === "scan"}
              Pair Device
            {:else if req?.initialTab === "join"}
              Join / Connect via Iroh
            {:else if req?.scope === "vault"}
              Share Vault
            {:else if req?.scope === "folder"}
              Share Folder: {req.targetPath || "/"}
            {:else}
              Share File: {req?.targetPath}
            {/if}
          </DialogTitle>
          <div class="rn-row" style="gap: 0.25rem; align-items: center;">
            <span class="rn-note-path rn-share-nodeid">
              Node ID: {collabStore.localNodeId ? `${collabStore.localNodeId.slice(0, 14)}…` : "initializing…"}
            </span>
            {#if collabStore.localNodeId}
              <button
                type="button"
                class="rn-icon-btn"
                aria-label={nodeIdCopied ? "Copied Node ID" : "Copy Node ID"}
                title={nodeIdCopied ? "Copied!" : "Copy Node ID"}
                onclick={async () => {
                  try {
                    await navigator.clipboard.writeText(collabStore.localNodeId);
                    nodeIdCopied = true;
                    setTimeout(() => (nodeIdCopied = false), 1500);
                  } catch {
                    // Ignore clipboard failure.
                  }
                }}
              >
                {#if nodeIdCopied}
                  <Check size={12} />
                {:else}
                  <Copy size={12} />
                {/if}
              </button>
            {/if}
          </div>
        </div>
      </div>
      <button
        type="button"
        class="rn-icon-btn"
        aria-label="Close"
        title="Close"
        onclick={closeModal}
      >
        <X size={16} />
      </button>
    </header>

    {#if req}
      <div class="rn-share-modal-scroll">
        <SharePanel bind:this={panelRef} {vaultPath} {entries} {deviceName} {req} {onSwitchVault} />
      </div>
    {/if}
  </DialogContent>
</Dialog>
