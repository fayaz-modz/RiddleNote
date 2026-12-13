<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { getCurrent as getDeepLinkUrls, onOpenUrl } from "@tauri-apps/plugin-deep-link";
  import QRCode from "qrcode";
  import { Button } from "@ui-sdk/svelte/button";
  import { Field, FieldDescription, FieldLabel } from "@ui-sdk/svelte/field";
  import { Input } from "@ui-sdk/svelte/input";
  import {
    SegmentedControl,
    SegmentedControlIndicator,
    SegmentedControlItem,
  } from "@ui-sdk/svelte/segmented-control";
  import { Separator } from "@ui-sdk/svelte/separator";
  import {
    FolderOpen,
    FolderPlus,
  } from "phosphor-svelte";
  import { AVATARS, avatarDataUrl, resolveAvatar } from "$lib/collab/avatars";
  import {
    configureSyncOnboarding,
    createVault,
    getDefaultVaultParent,
    openVault,
    pickDirectory,
  } from "$lib/api/vault";
  import type { AppConfig } from "$lib/types";

  interface Props {
    config: AppConfig;
    onComplete: (next: AppConfig) => void;
  }

  let { config, onComplete }: Props = $props();

  let step = $state<1 | 2>(1);
  let vaultMode = $state<"create" | "open">(
    untrack(() => (config.recentVaults.length > 0 ? "open" : "create"))
  );
  let vaultName = $state("My Riddle Vault");
  let parentDir = $state("");
  let defaultParent = $state("");

  let syncMode = $state<"skip" | "pair">("skip");
  let deviceName = $state(untrack(() => config.sync.deviceName || "My Device"));
  let avatarId = $state(
    untrack(
      () =>
        config.sync.avatarId ||
        resolveAvatar(undefined, config.sync.localNodeId).id
    )
  );
  let inviteTicket = $state(untrack(() => config.sync.pendingInvite || ""));
  let qrDataUrl = $state("");

  // On Android we use the native folder picker (pick_android_directory) with
  // MANAGE_EXTERNAL_STORAGE; iOS remains restricted to app-data storage.
  const folderPickerAvailable = !/iPhone|iPad|iPod/i.test(
    typeof navigator === "undefined" ? "" : navigator.userAgent
  );

  let busy = $state(false);
  let error = $state("");
  let workingConfig = $state<AppConfig>(untrack(() => config));

  onMount(async () => {
    const captureInvite = (urls: string[]) => {
      for (const url of urls) {
        if (url.startsWith("riddlenote://invite")) {
          inviteTicket = url;
          syncMode = "pair";
        }
      }
    };
    try {
      const initial = await getDeepLinkUrls();
      if (initial?.length) captureInvite(initial);
      await onOpenUrl(captureInvite);
    } catch {
      // Deep-link plugin unavailable in plain browser dev mode.
    }
    try {
      defaultParent = await getDefaultVaultParent();
    } catch {
      defaultParent = "";
    }
    try {
      const payload = JSON.stringify({
        nodeId: config.sync.localNodeId,
        device: config.sync.deviceName,
        protocol: "riddlenote-iroh-v1",
      });
      qrDataUrl = await QRCode.toDataURL(payload, {
        width: 240,
        margin: 1,
      });
    } catch {
      qrDataUrl = "";
    }
  });

  async function chooseParentDir() {
    error = "";
    try {
      const picked = await pickDirectory("Choose Parent Folder for New Vault");
      if (picked) parentDir = picked;
    } catch (e) {
      error = `Couldn't open the folder picker: ${String(e)}`;
    }
  }

  async function handleCreateVault() {
    error = "";
    if (!vaultName.trim()) {
      error = "Please enter a vault name.";
      return;
    }
    busy = true;
    try {
      workingConfig = await createVault(vaultName.trim(), parentDir || null);
      if (workingConfig.sync.onboardingCompleted && !inviteTicket) {
        const saved = await configureSyncOnboarding({
          enabled: workingConfig.sync.enabled,
          deviceName,
          avatarId,
        });
        onComplete(saved);
      } else {
        step = 2;
      }
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function handlePickExistingVault() {
    error = "";
    try {
      const picked = await pickDirectory("Open Existing Vault Folder");
      if (!picked) return;
      await handleOpenPath(picked);
    } catch (e) {
      error = `Couldn't open the folder picker: ${String(e)}`;
    }
  }

  async function handleOpenPath(path: string) {
    error = "";
    busy = true;
    try {
      workingConfig = await openVault(path);
      if (workingConfig.sync.onboardingCompleted && !inviteTicket) {
        const saved = await configureSyncOnboarding({
          enabled: workingConfig.sync.enabled,
          deviceName,
          avatarId,
        });
        onComplete(saved);
      } else {
        step = 2;
      }
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function handleFinishSync() {
    error = "";
    busy = true;
    try {
      const next = await configureSyncOnboarding({
        enabled: syncMode === "pair" || Boolean(inviteTicket.trim()),
        deviceName,
        avatarId,
        inviteTicket:
          syncMode === "pair" || inviteTicket.trim()
            ? inviteTicket
            : undefined,
      });
      onComplete(next);
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<section id="rn-onboarding" data-rn-step={step}>
  <div class="rn-onboarding-card">
    <header class="rn-onboarding-header">
      <div>
        <h1 class="rn-brand-title">RiddleNote</h1>
        <span class="rn-note-path">Local-first notes, embeddings &amp; P2P sync</span>
      </div>
      <span class="rn-step-badge">Step {step} / 2</span>
    </header>

    {#if error}
      <div class="rn-error-banner" role="alert">{error}</div>
    {/if}

    {#if inviteTicket.trim().startsWith("riddlenote://invite")}
      <div class="rn-collab-alert">
        Share invite link detected — choose your name, avatar, and vault to join.
      </div>
    {/if}

    {#if step === 1}
      <Field>
        <FieldLabel>Your Name</FieldLabel>
        <Input bind:value={deviceName} placeholder="e.g. Alice / ThinkPad" />
      </Field>

      <div class="rn-avatar-picker-block">
        <div class="rn-row-between">
          <span class="rn-note-path">Choose Avatar</span>
          <img
            class="rn-avatar-preview"
            src={avatarDataUrl(avatarId, workingConfig.sync.localNodeId)}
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
              onclick={() => (avatarId = av.id)}
            >
              <img src={avatarDataUrl(av.id)} alt={av.label} />
            </button>
          {/each}
        </div>
      </div>

      <Separator />
      <SegmentedControl
        class="rn-onboarding-tabs"
        aria-label="Vault setup mode"
        value={vaultMode}
        onValueChange={(val) => {
          if (val === "create" || val === "open") vaultMode = val;
        }}
      >
        <SegmentedControlIndicator />
        <SegmentedControlItem value="create">
          <FolderPlus size={14} />
          <span>Create</span>
        </SegmentedControlItem>
        <SegmentedControlItem value="open">
          <FolderOpen size={14} />
          <span>Open</span>
        </SegmentedControlItem>
      </SegmentedControl>

      {#if vaultMode === "create"}
        <Field>
          <FieldLabel>Vault Name</FieldLabel>
          <Input
            bind:value={vaultName}
            placeholder="e.g. Engineering Notebook"
          />
          <FieldDescription>
            Creates a scoped vault folder with a starter Welcome note and sample embeddings.
          </FieldDescription>
        </Field>

        <Field>
          <FieldLabel>Location</FieldLabel>
          <div class="rn-row">
            <Input
              value={parentDir || defaultParent || "App Data Directory"}
              readonly
              aria-label="Vault parent directory"
            />
            {#if folderPickerAvailable}
              <Button onclick={chooseParentDir} disabled={busy}>Browse…</Button>
            {/if}
          </div>
          <FieldDescription>
            {folderPickerAvailable
              ? "Leave default for cross-platform app storage (recommended on Android)."
              : "On mobile, vaults are stored in the app's private storage."}
          </FieldDescription>
        </Field>

        <div class="rn-row-between">
          <span></span>
          <Button
            class="rn-button-accent"
            onclick={handleCreateVault}
            disabled={busy}
          >
            {busy ? "Creating…" : "Create Vault →"}
          </Button>
        </div>
      {:else}
        <div class="rn-row-between">
          <span class="rn-note-path">
            {folderPickerAvailable
              ? "Select any folder on this device as your vault."
              : "Folder browsing isn't available on mobile. Open a recent vault below."}
          </span>
          {#if folderPickerAvailable}
            <Button class="rn-button-accent" onclick={handlePickExistingVault} disabled={busy}>
              Choose Folder…
            </Button>
          {/if}
        </div>

        {#if workingConfig.recentVaults.length > 0}
          <Separator />
          <div>
            <div class="rn-note-path" style="margin-bottom: 0.45rem;">Recent Vaults</div>
            <div class="rn-recent-list">
              {#each workingConfig.recentVaults as vault (vault.path)}
                <button
                  type="button"
                  class="rn-recent-item"
                  onclick={() => handleOpenPath(vault.path)}
                  disabled={busy}
                >
                  <span><strong>{vault.name}</strong></span>
                  <span class="rn-recent-path">{vault.path}</span>
                </button>
              {/each}
            </div>
          </div>
        {/if}
      {/if}
    {:else}
      <SegmentedControl
        aria-label="Device sync setup"
        value={syncMode}
        onValueChange={(val) => {
          if (val === "skip" || val === "pair") syncMode = val;
        }}
      >
        <SegmentedControlIndicator />
        <SegmentedControlItem value="skip">Skip for Now (Local Only)</SegmentedControlItem>
        <SegmentedControlItem value="pair">Add / Pair Device (Iroh)</SegmentedControlItem>
      </SegmentedControl>

      {#if syncMode === "skip"}
        <p style="margin: 0; color: var(--ui-muted-foreground);">
          Your vault stays 100% local on this device. You can pair other devices or a headless
          <code>riddlenote-syncd</code> node anytime from the status bar.
        </p>
      {:else}
        <Field>
          <FieldLabel>This Device Name</FieldLabel>
          <Input bind:value={deviceName} placeholder="e.g. ThinkPad Linux" />
        </Field>

        <div class="rn-qr-panel">
          <div class="rn-qr-box">
            {#if qrDataUrl}
              <img src={qrDataUrl} alt="Local Iroh Node QR Code" />
            {:else}
              <span class="rn-note-path">QR</span>
            {/if}
          </div>
          <div style="display: flex; flex-direction: column; gap: 0.5rem; min-width: 0;">
            <div class="rn-note-path">Persistent Node ID</div>
            <code class="rn-mono" style="font-size: 0.74rem; word-break: break-all;">
              {workingConfig.sync.localNodeId}
            </code>
            <Field>
              <FieldLabel>Accept Invite / Peer Ticket (Optional)</FieldLabel>
              <Input
                bind:value={inviteTicket}
                placeholder="Paste iroh doc/node ticket…"
              />
            </Field>
          </div>
        </div>
      {/if}

      <div class="rn-row-between">
        <Button onclick={() => (step = 1)} disabled={busy}>← Back</Button>
        <Button class="rn-button-accent" onclick={handleFinishSync} disabled={busy}>
          {syncMode === "skip" ? "Enter Vault" : "Save & Enter Vault"}
        </Button>
      </div>
    {/if}
  </div>
</section>
