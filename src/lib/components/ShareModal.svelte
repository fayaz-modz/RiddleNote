<script lang="ts">
  import { onDestroy } from "svelte";
  import QRCode from "qrcode";
  import jsQR from "jsqr";
  import { Button } from "@ui-sdk/svelte/button";
  import {
    Dialog,
    DialogBackdrop,
    DialogClose,
    DialogContent,
    DialogTitle,
  } from "@ui-sdk/svelte/dialog";
  import { Input } from "@ui-sdk/svelte/input";
  import { Switch, SwitchThumb } from "@ui-sdk/svelte/switch";
  import {
    ArrowLeft,
    ArrowsClockwise,
    Camera,
    Check,
    CheckCircle,
    Copy,
    FolderPlus,
    Key,
    LinkSimple,
    QrCode,
    ShareNetwork,
    Trash,
    UserPlus,
    X,
    XCircle,
  } from "phosphor-svelte";
  import {
    buildInviteLink,
    collabStore,
    deleteCollabShare,
    mountCollabShare,
    parseInviteLink,
    pollCollabJoin,
    requestCollabJoin,
    respondCollabJoin,
    saveCollabShare,
    shareLocalRoot,
    syncCollabShare,
  } from "$lib/collab/collab.svelte";
  import { createVaultEntry } from "$lib/api/vault";
  import type {
    OutgoingJoin,
    ShareEntry,
    SharePeerPermission,
    VaultEntry,
  } from "$lib/types";

  interface Props {
    vaultPath: string;
    entries: VaultEntry[];
    deviceName?: string;
    onClose: () => void;
  }

  let { vaultPath, entries, deviceName = "Peer", onClose }: Props = $props();

  let open = $derived(collabStore.dialogRequest !== null);
  let req = $derived(collabStore.dialogRequest);

  let mode = $state<"share" | "join" | "scan">("share");
  let inviteMethod = $state<"link" | "qr" | "key">("link");
  let qrDataUrl = $state("");
  let copied = $state(false);
  let statusText = $state("");
  let errorText = $state("");

  let joinInput = $state("");
  let newPeerKey = $state("");
  let newPeerName = $state("");
  let expandedPeerId = $state<string | null>(null);

  let scanning = $state(false);
  let videoEl = $state<HTMLVideoElement | null>(null);
  let mediaStream: MediaStream | null = null;
  let scanRaf = 0;

  let mountPath = $state("");
  let mounted = $state(false);

  let activeShare = $derived.by<ShareEntry | null>(() => {
    if (!req) return null;
    if (req.shareId) {
      return collabStore.shares.find((s) => s.id === req.shareId) ?? null;
    }
    const cleanTarget = req.targetPath.replace(/^\/+|\/+$/g, "");
    return (
      collabStore.shares.find(
        (s) =>
          s.scope === req.scope &&
          s.targetPath.replace(/^\/+|\/+$/g, "") === cleanTarget
      ) ?? null
    );
  });

  let scanJoin = $derived.by<OutgoingJoin | null>(() => {
    if (!req) return null;
    if (req.shareId) {
      return (
        collabStore.outgoingJoins.find((j) => j.shareId === req.shareId) ?? null
      );
    }
    return collabStore.outgoingJoins[collabStore.outgoingJoins.length - 1] ?? null;
  });

  let relatedPending = $derived(
    collabStore.pendingRequests.filter(
      (r) =>
        r.status === "pending" &&
        (!activeShare || r.shareId === activeShare.id)
    )
  );

  let inviteLink = $derived(activeShare ? buildInviteLink(activeShare) : "");

  function formatCode(code: string): string {
    const clean = (code || "").toUpperCase();
    return clean.length > 3 ? `${clean.slice(0, 3)}-${clean.slice(3)}` : clean;
  }

  $effect(() => {
    if (!req) {
      stopScanner();
      return;
    }
    mode = req.initialTab ?? "share";
    errorText = "";
    statusText = "";
    mounted = false;
    mountPath = "";
  });

  $effect(() => {
    if (mode === "scan" && scanJoin && !mountPath) {
      mountPath = scanJoin.shareName.replace(/[\\/:*?"<>|]/g, "-") || "Shared";
    }
  });

  $effect(() => {
    // Poll the owner while the invitation is waiting for approval.
    if (mode !== "scan" || scanJoin?.status !== "waiting") return;
    const timer = setInterval(() => {
      if (vaultPath) void pollCollabJoin(vaultPath, deviceName);
    }, 3000);
    return () => clearInterval(timer);
  });

  $effect(() => {
    const link = inviteLink;
    if (!link || inviteMethod !== "qr") {
      qrDataUrl = "";
      return;
    }
    void QRCode.toDataURL(link, { width: 220, margin: 1 })
      .then((url) => (qrDataUrl = url))
      .catch(() => (qrDataUrl = ""));
  });

  function stopScanner() {
    if (scanRaf) {
      cancelAnimationFrame(scanRaf);
      scanRaf = 0;
    }
    if (mediaStream) {
      for (const track of mediaStream.getTracks()) track.stop();
      mediaStream = null;
    }
    scanning = false;
  }

  onDestroy(() => stopScanner());

  async function startScanner() {
    errorText = "";
    try {
      mediaStream = await navigator.mediaDevices.getUserMedia({
        video: { facingMode: "environment" },
      });
      scanning = true;
      await Promise.resolve();
      if (videoEl) {
        videoEl.srcObject = mediaStream;
        await videoEl.play();
        const canvas = document.createElement("canvas");
        const ctx = canvas.getContext("2d");
        const tick = () => {
          if (!scanning || !videoEl || !ctx) return;
          if (videoEl.readyState === videoEl.HAVE_ENOUGH_DATA) {
            canvas.width = videoEl.videoWidth;
            canvas.height = videoEl.videoHeight;
            ctx.drawImage(videoEl, 0, 0, canvas.width, canvas.height);
            const imageData = ctx.getImageData(0, 0, canvas.width, canvas.height);
            const code = jsQR(imageData.data, imageData.width, imageData.height);
            if (code?.data) {
              joinInput = code.data;
              stopScanner();
              void handleJoinRaw();
              return;
            }
          }
          scanRaf = requestAnimationFrame(tick);
        };
        scanRaf = requestAnimationFrame(tick);
      }
    } catch (err) {
      errorText = `Camera access denied or unavailable: ${String(err)}`;
      stopScanner();
    }
  }

  async function ensureShareCreated() {
    if (!req || activeShare) return activeShare;
    const cleanTarget = req.targetPath.replace(/^\/+|\/+$/g, "");
    const label =
      req.scope === "vault"
        ? "Whole Vault"
        : cleanTarget.split("/").pop() || cleanTarget;
    const fresh: ShareEntry = {
      id: `${req.scope}-${Date.now().toString(36)}`,
      name: label,
      scope: req.scope,
      targetPath: cleanTarget,
      topicId: "",
      ownerNodeId: collabStore.localNodeId,
      ownerName: deviceName,
      shareMedia: req.scope !== "file",
      peers: [],
      localRoot: "",
      createdAt: 0,
    };
    await saveCollabShare(vaultPath, fresh);
    return (
      collabStore.shares.find(
        (s) =>
          s.scope === req.scope &&
          s.targetPath.replace(/^\/+|\/+$/g, "") === cleanTarget
      ) ?? null
    );
  }

  async function toggleShareMedia(checked: boolean) {
    if (!activeShare) return;
    await saveCollabShare(vaultPath, { ...activeShare, shareMedia: checked });
  }

  async function addPeer() {
    errorText = "";
    const key = newPeerKey.trim();
    if (!key) return;
    const share = await ensureShareCreated();
    if (!share) return;
    if (share.peers.some((p) => p.nodeId === key)) {
      errorText = "Device / user already added";
      return;
    }
    const nextPeer: SharePeerPermission = {
      nodeId: key,
      name: newPeerName.trim() || `Peer ${key.slice(0, 6)}`,
      role: "editor",
      allowedPaths: [],
    };
    await saveCollabShare(vaultPath, {
      ...share,
      peers: [...share.peers, nextPeer],
    });
    newPeerKey = "";
    newPeerName = "";
    statusText = "Added peer to share";
  }

  async function updatePeerRole(nodeId: string, role: "editor" | "viewer") {
    if (!activeShare) return;
    await saveCollabShare(vaultPath, {
      ...activeShare,
      peers: activeShare.peers.map((p) =>
        p.nodeId === nodeId ? { ...p, role } : p
      ),
    });
  }

  async function togglePeerPath(nodeId: string, relPath: string) {
    if (!activeShare) return;
    await saveCollabShare(vaultPath, {
      ...activeShare,
      peers: activeShare.peers.map((p) => {
        if (p.nodeId !== nodeId) return p;
        const exists = p.allowedPaths.includes(relPath);
        return {
          ...p,
          allowedPaths: exists
            ? p.allowedPaths.filter((x) => x !== relPath)
            : [...p.allowedPaths, relPath],
        };
      }),
    });
  }

  async function removePeer(nodeId: string) {
    if (!activeShare) return;
    await saveCollabShare(vaultPath, {
      ...activeShare,
      peers: activeShare.peers.filter((p) => p.nodeId !== nodeId),
    });
  }

  async function handleJoinRaw() {
    errorText = "";
    statusText = "";
    const raw = joinInput.trim();
    if (!raw) return;
    try {
      const res = await requestCollabJoin(vaultPath, raw, deviceName);
      const parsed = parseInviteLink(raw);
      const join = parsed?.id
        ? res.outgoingJoins.find((j) => j.shareId === parsed.id)
        : res.outgoingJoins[res.outgoingJoins.length - 1];
      if (join) {
        openShareDialogScan(join.shareId);
      }
      joinInput = "";
      mode = "scan";
    } catch (err) {
      errorText = String(err);
    }
  }

  function openShareDialogScan(shareId: string) {
    collabStore.dialogRequest = {
      scope: "vault",
      targetPath: "",
      initialTab: "scan",
      shareId,
      invite: joinInput,
    };
  }

  async function acceptRequest(requestId: string) {
    try {
      await respondCollabJoin(vaultPath, requestId, true);
      statusText = "Device approved";
    } catch (err) {
      errorText = String(err);
    }
  }

  async function rejectRequest(requestId: string) {
    try {
      await respondCollabJoin(vaultPath, requestId, false);
      statusText = "Invitation rejected";
    } catch (err) {
      errorText = String(err);
    }
  }

  async function createAndMount() {
    errorText = "";
    if (!scanJoin) return;
    const clean = mountPath.replace(/^\/+|\/+$/g, "").trim();
    if (!clean) {
      errorText = "Choose a folder inside the vault";
      return;
    }
    try {
      const exists = entries.some(
        (e) => e.isDir && e.relPath.replace(/^\/+|\/+$/g, "") === clean
      );
      if (!exists) {
        try {
          await createVaultEntry(vaultPath, clean, true);
        } catch {
          // The folder may already exist on disk; mount creates it anyway.
        }
      }
      await mountCollabShare(vaultPath, scanJoin.shareId, clean);
      mounted = true;
      statusText = `Syncing into ${clean}. Changes sync automatically in the background.`;
    } catch (err) {
      errorText = String(err);
    }
  }

  async function copyText(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
      setTimeout(() => (copied = false), 1500);
    } catch {
      // Ignore clipboard failure.
    }
  }

  let scopedEntries = $derived.by(() => {
    if (!activeShare) return [];
    if (activeShare.scope === "vault") return entries;
    const target = shareLocalRoot(activeShare);
    return entries.filter(
      (e) => e.relPath === target || e.relPath.startsWith(`${target}/`)
    );
  });
</script>

<Dialog
  {open}
  onOpenChange={(next) => {
    if (!next) {
      stopScanner();
      onClose();
    }
  }}
>
  <DialogBackdrop />
  <DialogContent class="rn-share-dialog" aria-label="Share & Collaborate">
    <header class="rn-settings-header rn-share-header">
      <div class="rn-share-header-left">
        <button
          type="button"
          class="rn-icon-btn"
          aria-label="Back"
          onclick={() => {
            stopScanner();
            onClose();
          }}
        >
          <ArrowLeft size={16} />
        </button>
        <div class="rn-share-header-titles">
          <DialogTitle class="rn-share-title">
            {#if mode === "scan"}
              Pair Device
            {:else if mode === "join"}
              Join / Connect via Iroh
            {:else if req?.scope === "vault"}
              Share Vault
            {:else if req?.scope === "folder"}
              Share Folder: {req.targetPath || "/"}
            {:else}
              Share File: {req?.targetPath}
            {/if}
          </DialogTitle>
          <div class="rn-note-path rn-share-nodeid">
            Node ID: {collabStore.localNodeId ? `${collabStore.localNodeId.slice(0, 14)}…` : "initializing…"}
          </div>
        </div>
      </div>
      <div class="rn-row rn-share-header-actions">
        <Button
          class={mode === "share" ? "rn-button-accent" : ""}
          onclick={() => {
            stopScanner();
            mode = "share";
          }}
        >
          <ShareNetwork size={14} />
          <span>Share</span>
        </Button>
        <Button
          class={mode !== "share" ? "rn-button-accent" : ""}
          onclick={() => {
            stopScanner();
            mode = "join";
          }}
        >
          <UserPlus size={14} />
          <span>Join / Scan</span>
        </Button>
      </div>
    </header>

    <div class="rn-settings-scroll">
      {#if errorText}
        <div class="rn-collab-alert is-error">{errorText}</div>
      {/if}
      {#if statusText}
        <div class="rn-collab-alert is-ok">{statusText}</div>
      {/if}

      {#if mode === "scan"}
        <div class="rn-pair-card">
          {#if !scanJoin}
            <div class="rn-setting-title">Waiting for the device…</div>
            <div class="rn-setting-desc">
              The invitation could not be queued yet. Keep this window open.
            </div>
          {:else}
            <div class="rn-pair-device">{scanJoin.shareName}</div>
            <div class="rn-setting-desc">
              from {scanJoin.ownerName || scanJoin.ownerNodeId.slice(0, 12)}
            </div>

            {#if scanJoin.status === "waiting"}
              <div class="rn-pair-code">{formatCode(scanJoin.pairingCode)}</div>
              <div class="rn-pair-state">
                <span class="rn-pair-dot"></span>
                Waiting for approval on the other device…
              </div>
              <div class="rn-setting-desc">
                Check that the other device shows the same key, then accept it
                there.
              </div>
              {#if scanJoin.lastError}
                <div class="rn-collab-alert is-error" style="margin-top: 0.5rem;">
                  {scanJoin.lastError}
                </div>
              {/if}
            {:else if scanJoin.status === "accepted" || scanJoin.status === "mounted"}
              <div class="rn-pair-state is-ok">
                <CheckCircle size={16} />
                Approval accepted
              </div>
              {#if mounted || scanJoin.status === "mounted"}
                <div class="rn-setting-desc">
                  This share is synced into
                  <strong>{scanJoin.localPath || mountPath}</strong>. Sync runs in
                  the background.
                </div>
                <div class="rn-row" style="margin-top: 0.5rem;">
                  <Button
                    onclick={() =>
                      scanJoin && void syncCollabShare(vaultPath, scanJoin.shareId)}
                  >
                    <ArrowsClockwise size={14} />
                    <span>Sync now</span>
                  </Button>
                </div>
                {#if collabStore.status}
                  <div class="rn-collab-alert is-warn" style="margin-top: 0.5rem;">
                    {collabStore.status}
                  </div>
                {/if}
              {:else}
                <div class="rn-setting-title" style="margin-top: 1rem;">
                  Create a folder in this vault to sync into
                </div>
                <div class="rn-row" style="width: 100%;">
                  <Input
                    bind:value={mountPath}
                    placeholder="e.g. Projects/Shared"
                    aria-label="Local folder"
                  />
                  <Button class="rn-button-accent" onclick={createAndMount}>
                    <FolderPlus size={14} />
                    <span>Create & sync</span>
                  </Button>
                </div>
                <div class="rn-setting-desc">
                  Everything from the shared folder will be merged into this
                  folder. Nothing is deleted or overwritten.
                </div>
              {/if}
            {:else if scanJoin.status === "rejected"}
              <div class="rn-pair-state is-error">
                <XCircle size={16} />
                Invitation rejected by the other device
              </div>
            {:else}
              <div class="rn-pair-state">
                <span class="rn-pair-dot"></span>
                Waiting…
              </div>
            {/if}
          {/if}
        </div>
      {:else if mode === "join"}
        <div class="rn-settings-group">
          <div class="rn-setting-row rn-setting-col">
            <div class="rn-setting-title">Paste invite link, JSON ticket, or Iroh key</div>
            <div class="rn-row" style="width: 100%;">
              <Input
                bind:value={joinInput}
                placeholder="riddlenote://invite?payload=... or iroh node key"
                aria-label="Invite link or iroh key"
              />
              <Button class="rn-button-accent" onclick={handleJoinRaw}>
                Join
              </Button>
            </div>
          </div>

          <div class="rn-setting-row rn-setting-col">
            <div class="rn-row" style="justify-content: space-between; width: 100%;">
              <div>
                <div class="rn-setting-title">Scan QR Code</div>
                <div class="rn-setting-desc">
                  Scan a friend's invite QR directly using the camera.
                </div>
              </div>
              {#if scanning}
                <Button onclick={stopScanner}>Stop camera</Button>
              {:else}
                <Button onclick={startScanner}>
                  <Camera size={14} />
                  <span>Scan QR</span>
                </Button>
              {/if}
            </div>
            {#if scanning}
              <video
                bind:this={videoEl}
                playsinline
                muted
                class="rn-qr-scanner-video"
              ></video>
            {/if}
          </div>
        </div>
      {:else}
        {#if !activeShare}
          <div class="rn-settings-group">
            <div class="rn-setting-row">
              <div>
                <div class="rn-setting-title">Start P2P Iroh Share</div>
                <div class="rn-setting-desc">
                  Creates a live CRDT collaboration + file sync topic for this {req?.scope ?? "item"}.
                </div>
              </div>
              <Button class="rn-button-accent" onclick={() => void ensureShareCreated()}>
                Enable Sharing
              </Button>
            </div>
          </div>
        {:else}
          {#if relatedPending.length > 0}
            <div class="rn-settings-group-title">Pending invitations</div>
            <div class="rn-settings-group">
              {#each relatedPending as pending (pending.id)}
                <div class="rn-setting-row rn-setting-col">
                  <div class="rn-row" style="justify-content: space-between; width: 100%;">
                    <div>
                      <div class="rn-setting-title">
                        {pending.requesterName || pending.requesterNodeId.slice(0, 8)}
                      </div>
                      <div class="rn-note-path">
                        wants to join {pending.shareName}
                      </div>
                    </div>
                    <div class="rn-pair-code is-small">
                      {formatCode(pending.pairingCode)}
                    </div>
                    <div class="rn-row">
                      <Button
                        class="rn-button-accent"
                        onclick={() => void acceptRequest(pending.id)}
                      >
                        <Check size={14} />
                        <span>Accept</span>
                      </Button>
                      <Button
                        class="rn-ctx-danger"
                        onclick={() => void rejectRequest(pending.id)}
                      >
                        <X size={14} />
                        <span>Reject</span>
                      </Button>
                    </div>
                  </div>
                </div>
              {/each}
            </div>
          {/if}

          <div class="rn-share-plain-section" style="display: flex; flex-direction: column; gap: 0.65rem;">
            {#if activeShare.scope === "file"}
              <div class="rn-setting-row">
                <div>
                  <div class="rn-setting-title">Share linked media & attachments</div>
                  <div class="rn-setting-desc">
                    When off, pasted images are embedded as base64 in this file instead of separate attachments.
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
            {/if}

            <div class="rn-row" style="justify-content: space-between; width: 100%; flex-wrap: wrap; gap: 0.4rem;">
              <div class="rn-row">
                <Button
                  class={inviteMethod === "link" ? "rn-button-accent" : ""}
                  title="Invite Link"
                  aria-label="Invite Link"
                  onclick={() => (inviteMethod = "link")}
                >
                  <LinkSimple size={15} />
                </Button>
                <Button
                  class={inviteMethod === "qr" ? "rn-button-accent" : ""}
                  title="QR Code"
                  aria-label="QR Code"
                  onclick={() => (inviteMethod = "qr")}
                >
                  <QrCode size={15} />
                </Button>
                <Button
                  class={inviteMethod === "key" ? "rn-button-accent" : ""}
                  title="Iroh Key"
                  aria-label="Iroh Key"
                  onclick={() => (inviteMethod = "key")}
                >
                  <Key size={15} />
                </Button>
              </div>
              <div class="rn-row">
                <Button
                  onclick={() =>
                    activeShare && void syncCollabShare(vaultPath, activeShare.id)}
                >
                  <ArrowsClockwise size={14} />
                  <span>Sync now</span>
                </Button>
                <Button
                  class="rn-ctx-danger"
                  onclick={() =>
                    activeShare && void deleteCollabShare(vaultPath, activeShare.id)}
                >
                  <Trash size={14} />
                  <span>Stop</span>
                </Button>
              </div>
            </div>

            {#if inviteMethod === "link"}
              <div class="rn-row" style="width: 100%;">
                <Input value={inviteLink} readonly aria-label="Invite link" />
                <Button
                  title={copied ? "Copied" : "Copy link"}
                  aria-label="Copy link"
                  onclick={() => void copyText(inviteLink)}
                >
                  {#if copied}<Check size={15} />{:else}<Copy size={15} />{/if}
                </Button>
              </div>
            {:else if inviteMethod === "qr"}
              <div class="rn-qr-share-box">
                {#if qrDataUrl}
                  <img src={qrDataUrl} alt="Share QR code" />
                {/if}
                <div class="rn-setting-desc">
                  Scanning opens RiddleNote directly via <code>riddlenote://</code> deep link.
                </div>
              </div>
            {:else}
              <div class="rn-row" style="width: 100%;">
                <Input
                  value={collabStore.localNodeId}
                  readonly
                  aria-label="Your Iroh Node Key"
                />
                <Button
                  title={copied ? "Copied" : "Copy key"}
                  aria-label="Copy key"
                  onclick={() => void copyText(collabStore.localNodeId)}
                >
                  {#if copied}<Check size={15} />{:else}<Copy size={15} />{/if}
                </Button>
              </div>
            {/if}
          </div>

          <div class="rn-settings-group-title">
            Devices & Users ({activeShare.peers.length})
          </div>
          <div class="rn-row" style="width: 100%; flex-wrap: wrap; gap: 0.4rem;">
            <Input
              bind:value={newPeerName}
              placeholder="Name (e.g. Alice / Phone)"
              aria-label="Peer name"
            />
            <Input
              bind:value={newPeerKey}
              placeholder="Paste peer Iroh key"
              aria-label="Peer iroh key"
            />
            <Button class="rn-button-accent" onclick={() => void addPeer()}>
              Add
            </Button>
          </div>
          <div class="rn-settings-group">

            {#each activeShare.peers as peer (peer.nodeId)}
              {@const pStatus = collabStore.peerStatuses.find((ps) => ps.nodeId === peer.nodeId)}
              <div class="rn-setting-row rn-setting-col">
                <div class="rn-row" style="justify-content: space-between; width: 100%;">
                  <div>
                    <div class="rn-setting-title rn-row">
                      <span
                        class="rn-online-dot"
                        data-online={pStatus?.online ? "true" : "false"}
                        title={pStatus?.online ? "Online" : "Offline"}
                      ></span>
                      <span>{pStatus?.name || peer.name}</span>
                    </div>
                    <div class="rn-note-path">
                      {peer.nodeId.slice(0, 18)}…
                      {#if pStatus?.online && pStatus.openFiles?.[activeShare.id]}
                        • editing {pStatus.openFiles[activeShare.id]}
                      {/if}
                    </div>
                  </div>
                  <div class="rn-row">
                    <Button
                      onclick={() =>
                        void updatePeerRole(
                          peer.nodeId,
                          peer.role === "editor" ? "viewer" : "editor"
                        )}
                    >
                      <span>{peer.role === "editor" ? "Editor" : "Viewer"}</span>
                    </Button>
                    <Button
                      onclick={() =>
                        (expandedPeerId =
                          expandedPeerId === peer.nodeId ? null : peer.nodeId)}
                    >
                      <span>
                        {peer.allowedPaths.length === 0
                          ? "All files"
                          : `${peer.allowedPaths.length} ticked`}
                      </span>
                    </Button>
                    <Button
                      class="rn-ctx-danger"
                      onclick={() => void removePeer(peer.nodeId)}
                    >
                      <Trash size={14} />
                    </Button>
                  </div>
                </div>

                {#if expandedPeerId === peer.nodeId}
                  <div class="rn-perm-checklist">
                    <div class="rn-setting-desc">
                      Tick specific files/folders (leave all unticked for full {activeShare.scope} access):
                    </div>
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
                {/if}
              </div>
            {/each}
          </div>

          {#if collabStore.trustedDevices.length > 0}
            <div class="rn-settings-group-title">Trusted devices</div>
            <div class="rn-settings-group">
              {#each collabStore.trustedDevices as device (device.nodeId)}
                {@const dStatus = collabStore.peerStatuses.find((ps) => ps.nodeId === device.nodeId)}
                <div class="rn-setting-row">
                  <div>
                    <div class="rn-setting-title rn-row">
                      <span
                        class="rn-online-dot"
                        data-online={dStatus?.online ? "true" : "false"}
                      ></span>
                      <span>{dStatus?.name || device.name}</span>
                    </div>
                    <div class="rn-note-path">{device.nodeId.slice(0, 18)}…</div>
                  </div>
                  <span class="rn-prop-chip">
                    <CheckCircle size={12} /> {dStatus?.online ? "online" : "trusted"}
                  </span>
                </div>
              {/each}
            </div>
          {/if}
        {/if}
      {/if}
    </div>
  </DialogContent>
</Dialog>
