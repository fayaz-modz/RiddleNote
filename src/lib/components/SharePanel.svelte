<script lang="ts">
  import { onDestroy } from "svelte";
  import QRCode from "qrcode";
  import jsQR from "jsqr";
  import { Button } from "@ui-sdk/svelte/button";
  import {
    Dialog,
    DialogBackdrop,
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
  import { Tabs, TabsList, TabsTab } from "@ui-sdk/svelte/tabs";
  import {
    ArrowsClockwise,
    Camera,
    Check,
    CheckCircle,
    Copy,
    DotsThreeVertical,
    FolderPlus,
    Key,
    LinkSimple,
    PencilSimple,
    QrCode,
    ShareNetwork,
    Trash,
    UserPlus,
    X,
    XCircle,
  } from "phosphor-svelte";
  import { avatarDataUrl } from "$lib/collab/avatars";
  import {
    buildInviteLink,
    closeShareDialog,
    collabStore,
    deleteCollabShare,
    findOverlappingShares,
    getPeerAvatarId,
    getPeerDisplayName,
    mountCollabShare,
    parseInviteLink,
    pollCollabJoin,
    pushShareToPeer,
    replacePeerId,
    removeTrustedDevice,
    requestCollabJoin,
    respondCollabJoin,
    saveCollabShare,
    shareLocalRoot,
    setPeerDisplayName,
    syncCollabShare,
    type ShareDialogRequest,
  } from "$lib/collab/collab.svelte";
  import {
    createVault,
    createVaultEntry,
    getDefaultVaultParent,
    pickDirectory,
  } from "$lib/api/vault";
  import type {
    AppConfig,
    OutgoingJoin,
    ShareEntry,
    SharePeerPermission,
    VaultEntry,
  } from "$lib/types";

  interface Props {
    vaultPath: string;
    entries: VaultEntry[];
    deviceName?: string;
    req: ShareDialogRequest;
    onSwitchVault?: (next: AppConfig) => void;
  }

  let { vaultPath, entries, deviceName = "Peer", req, onSwitchVault }: Props = $props();

  let mode = $state<"share" | "join" | "scan">("share");
  let inviteMethod = $state<"link" | "qr" | "key">("link");
  let qrDataUrl = $state("");
  let copied = $state(false);
  let statusText = $state("");
  let errorText = $state("");

  let joinInput = $state("");
  let newPeerKey = $state("");
  let newPeerName = $state("");
  let trustedMenu = $state<{
    nodeId: string;
    displayName: string;
    left: number;
    top: number;
  } | null>(null);
  let renamingDeviceId = $state<string | null>(null);
  let deviceAliasDraft = $state("");
  let expandedPeerId = $state<string | null>(null);
  let replacingPeerId = $state<string | null>(null);
  let replacePeerKey = $state("");
  let activeScanShareId = $state<string | null>(null);

  let scanning = $state(false);
  let scanTarget = $state<"join" | "peer" | "replace">("join");
  let videoEl = $state<HTMLVideoElement | null>(null);
  let mediaStream: MediaStream | null = null;
  let scanRaf = 0;

  let mountPath = $state("");
  let mounted = $state(false);
  let vaultMountMode = $state<"new-vault" | "merge" | "subfolder">("new-vault");
  let newVaultName = $state("");
  let newVaultParentDir = $state("");
  let defaultVaultParent = $state("");
  const folderPickerAvailable =
    typeof navigator === "undefined" ||
    !/iPhone|iPad|iPod/i.test(navigator.userAgent);

  $effect(() => {
    if (scanJoin?.scope === "vault" && !defaultVaultParent) {
      getDefaultVaultParent()
        .then((dir) => {
          defaultVaultParent = dir;
        })
        .catch(() => {});
    }
  });

  async function pickNewVaultParentDir() {
    const picked = await pickDirectory("Choose Parent Folder for New Vault");
    if (picked) newVaultParentDir = picked;
  }

  let scanJoinOverlaps = $derived.by(() => {
    if (!scanJoin || scanJoin.status !== "accepted") return [];
    if (scanJoin.scope === "vault" && vaultMountMode === "new-vault") return [];
    const localRoot =
      scanJoin.scope === "vault"
        ? vaultMountMode === "merge"
          ? ""
          : mountPath.replace(/^\/+|\/+$/g, "").trim()
        : mountPath.replace(/^\/+|\/+$/g, "").trim();
    return findOverlappingShares({
      shareId: scanJoin.shareId,
      scope: scanJoin.scope,
      localRoot,
      targetPath: scanJoin.targetPath,
      peerNodeIds: [scanJoin.ownerNodeId],
    });
  });

  let activeShare = $derived.by<ShareEntry | null>(() => {
    if (req.shareId) {
      return collabStore.shares.find((s) => s.id === req.shareId) ?? null;
    }
    const cleanTarget = req.targetPath.replace(/^\/+|\/+$/g, "");
    const clean = (p: string) => p.replace(/^\/+|\/+$/g, "");
    return (
      collabStore.shares.find(
        (s) => s.scope === req.scope && clean(s.targetPath) === cleanTarget
      ) ??
      // Receiver shares: the explorer passes the LOCAL mount path, which
      // differs from the owner's targetPath (e.g. a vault mounted as a
      // subfolder). Match by local root instead.
      (cleanTarget
        ? (collabStore.shares.find((s) => {
            const root = clean(shareLocalRoot(s));
            return (
              root === cleanTarget ||
              (root !== "" && clean(`${root}/${clean(s.targetPath)}`) === cleanTarget)
            );
          }) ?? null)
        : null)
    );
  });

  let scanJoin = $derived.by<OutgoingJoin | null>(() => {
    const id = activeScanShareId ?? req.shareId;
    if (id) {
      return collabStore.outgoingJoins.find((j) => j.shareId === id) ?? null;
    }
    return collabStore.outgoingJoins[collabStore.outgoingJoins.length - 1] ?? null;
  });

  let visibleTrustedDevices = $derived(
    collabStore.trustedDevices.filter((d) => d.nodeId !== collabStore.localNodeId)
  );

  let relatedPending = $derived(
    collabStore.pendingRequests.filter(
      (r) =>
        r.status === "pending" &&
        (!activeShare || r.shareId === activeShare.id)
    )
  );

  let inviteLink = $derived(activeShare ? buildInviteLink(activeShare, deviceName) : "");

  function formatCode(code: string): string {
    const clean = (code || "").toUpperCase();
    return clean.length > 3 ? `${clean.slice(0, 3)}-${clean.slice(3)}` : clean;
  }

  $effect(() => {
    mode = req.initialTab ?? "share";
    activeScanShareId = req.shareId ?? null;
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

  export function stopScanner() {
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

  async function startScanner(target: "join" | "peer" | "replace" = "join") {
    errorText = "";
    scanTarget = target;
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
              const scanned = code.data.trim();
              stopScanner();
              if (scanTarget === "peer") {
                const dev = parseDevicePayload(scanned);
                if (dev) {
                  newPeerKey = dev.nodeId;
                  if (dev.name && !newPeerName.trim()) newPeerName = dev.name;
                  void addPeer();
                  return;
                }
              }
              if (scanTarget === "replace" && replacingPeerId) {
                const dev = parseDevicePayload(scanned);
                const parsedId = dev?.nodeId || scanned;
                replacePeerKey = parsedId;
                void commitReplacePeerId(replacingPeerId, parsedId, dev?.name);
                return;
              }
              joinInput = scanned;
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

  async function commitReplacePeerId(
    oldNodeId: string,
    rawInput: string,
    scannedName?: string
  ) {
    if (!activeShare) return;
    errorText = "";
    statusText = "";
    const trimmed = rawInput.trim();
    if (!trimmed) {
      errorText = "Paste a new device ID or scan its QR code.";
      return;
    }
    const dev = parseDevicePayload(trimmed);
    const nextNodeId = (dev?.nodeId || trimmed).trim();
    const nextName = scannedName || dev?.name || undefined;
    try {
      await replacePeerId(
        vaultPath,
        activeShare.id,
        oldNodeId,
        nextNodeId,
        nextName
      );
      replacingPeerId = null;
      replacePeerKey = "";
      statusText = "Device ID updated and synced to all members.";
    } catch (err) {
      errorText = String(err);
    }
  }

  async function ensureShareCreated() {
    if (activeShare) return activeShare;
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
    statusText = "";
    const key = newPeerKey.trim();
    if (!key) return;
    try {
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
      await pushShareToPeer(vaultPath, share.id, key, nextPeer.name);
      newPeerKey = "";
      newPeerName = "";
      statusText = "Added device and sent share invitation";
    } catch (err) {
      errorText = String(err);
    }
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

  function parseDevicePayload(raw: string): { nodeId: string; name?: string } | null {
    const trimmed = raw.trim();
    if (!trimmed) return null;
    if (trimmed.startsWith("{")) {
      try {
        const parsed = JSON.parse(trimmed) as Record<string, unknown>;
        if (
          typeof parsed.nodeId === "string" &&
          parsed.nodeId.trim() &&
          typeof parsed.id !== "string"
        ) {
          const name =
            typeof parsed.device === "string"
              ? parsed.device.trim()
              : typeof parsed.name === "string"
                ? parsed.name.trim()
                : undefined;
          return { nodeId: parsed.nodeId.trim(), name: name || undefined };
        }
      } catch {
        return null;
      }
    }
    if (/^[a-f0-9]{64}$/i.test(trimmed) || /^[a-z2-7]{52}$/i.test(trimmed)) {
      return { nodeId: trimmed };
    }
    return null;
  }

  async function addScannedDevice(nodeId: string, name?: string) {
    if (!vaultPath.trim()) {
      errorText = "No vault is open. Open or create a vault first, then scan again.";
      return;
    }
    const share = await ensureShareCreated();
    if (!share) return;
    if (share.peers.some((p) => p.nodeId === nodeId)) {
      statusText = `Device ${name || nodeId.slice(0, 8)} is already added`;
      return;
    }
    const nextPeer: SharePeerPermission = {
      nodeId,
      name: name?.trim() || `Peer ${nodeId.slice(0, 6)}`,
      role: "editor",
      allowedPaths: [],
    };
    await saveCollabShare(vaultPath, {
      ...share,
      peers: [...share.peers, nextPeer],
    });
    await pushShareToPeer(vaultPath, share.id, nodeId, nextPeer.name);
    statusText = `Added ${nextPeer.name} and sent share invitation`;
  }

  async function handleJoinRaw() {
    errorText = "";
    statusText = "";
    if (!vaultPath.trim()) {
      errorText = "No vault is open. Open or create a vault first, then scan again.";
      return;
    }
    const raw = joinInput.trim();
    if (!raw) return;
    const device = parseDevicePayload(raw);
    if (device) {
      try {
        await addScannedDevice(device.nodeId, device.name);
        joinInput = "";
        mode = "share";
      } catch (err) {
        errorText = String(err);
      }
      return;
    }
    try {
      const res = await requestCollabJoin(vaultPath, raw, deviceName);
      const parsed = parseInviteLink(raw);
      const join = parsed?.id
        ? res.outgoingJoins.find((j) => j.shareId === parsed.id)
        : res.outgoingJoins[res.outgoingJoins.length - 1];
      if (join) {
        activeScanShareId = join.shareId;
      }
      joinInput = "";
      mode = "scan";
    } catch (err) {
      const msg = String(err);
      errorText = msg.includes("Invalid vault path")
        ? `The current vault folder could not be found (${vaultPath}). Reopen it from the vault manager, then scan again.`
        : msg;
    }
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
    if (scanJoin.scope === "vault" && vaultMountMode === "new-vault") {
      const vName = (newVaultName || scanJoin.shareName || "Shared Vault").trim();
      if (!vName) {
        errorText = "Enter a name for the new vault";
        return;
      }
      try {
        const nextCfg = await createVault(vName, newVaultParentDir || null, false);
        const targetVault = nextCfg.activeVaultPath;
        if (targetVault) {
          await mountCollabShare(vaultPath, scanJoin.shareId, "", undefined, targetVault);
        }
        // Leave scan mode before switching vaults: the new vault has no
        // outgoing join, so staying in "scan" would render the
        // "invitation could not be queued yet" waiting card forever.
        // (In Settings this panel stays mounted across the switch;
        // closeShareDialog only dismisses the standalone dialog.)
        activeScanShareId = null;
        mounted = true;
        mode = "share";
        statusText = "Vault created — this share is now syncing into it in the background.";
        closeShareDialog();
        onSwitchVault?.(nextCfg);
      } catch (err) {
        errorText = String(err);
      }
      return;
    }
    const supersedeIds = scanJoinOverlaps.map((o) => o.share.id);
    if (scanJoin.scope === "vault" && vaultMountMode === "merge") {
      try {
        await mountCollabShare(vaultPath, scanJoin.shareId, "", supersedeIds);
        mounted = true;
        statusText = "Merged into current vault — syncing files";
      } catch (err) {
        errorText = String(err);
      }
      return;
    }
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
          // Folder may already exist on disk; mount creates it anyway.
        }
      }
      await mountCollabShare(vaultPath, scanJoin.shareId, clean, supersedeIds);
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
    const target = activeShare.localRoot || activeShare.targetPath;
    const clean = target.replace(/^\/+|\/+$/g, "");
    return entries.filter(
      (e) => e.relPath === clean || e.relPath.startsWith(`${clean}/`)
    );
  });
</script>

<Tabs
  class="rn-share-tabs"
  value={mode === "share" ? "share" : "join"}
  onValueChange={(value) => {
    stopScanner();
    mode = value === "share" ? "share" : "join";
  }}
>
  <TabsList aria-label="Share mode" class="rn-share-tablist">
    <TabsTab value="share" class="rn-share-tab">
      <ShareNetwork size={14} />
      <span>Share</span>
    </TabsTab>
    <TabsTab value="join" class="rn-share-tab">
      <UserPlus size={14} />
      <span>Join / Scan</span>
    </TabsTab>
  </TabsList>
</Tabs>

<div class="rn-share-panel-body">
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
            Check that the other device shows the same key, then accept it there.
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
              <strong>{scanJoin.localPath || mountPath}</strong>. Sync runs in the background.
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
          {:else if scanJoin.scope === "vault"}
            <div class="rn-setting-title" style="margin-top: 0.9rem;">
              How would you like to sync this shared vault?
            </div>
            <SegmentedControl
              aria-label="Vault sync target"
              value={vaultMountMode}
              onValueChange={(val) => {
                if (val === "new-vault" || val === "merge" || val === "subfolder") {
                  vaultMountMode = val;
                }
              }}
            >
              <SegmentedControlIndicator />
              <SegmentedControlItem value="new-vault">New vault</SegmentedControlItem>
              <SegmentedControlItem value="merge">Merge here</SegmentedControlItem>
              <SegmentedControlItem value="subfolder">Subfolder</SegmentedControlItem>
            </SegmentedControl>

            {#if vaultMountMode === "new-vault"}
              <div class="rn-stack" style="gap: 0.5rem; margin-top: 0.5rem;">
                <Input
                  bind:value={newVaultName}
                  placeholder={scanJoin.shareName || "Shared Vault"}
                  aria-label="New vault name"
                />
                <div class="rn-row" style="gap: 0.45rem;">
                  <Input
                    value={newVaultParentDir}
                    placeholder={defaultVaultParent || "Default app directory"}
                    readonly
                    aria-label="New vault parent folder"
                    style="flex: 1; min-width: 0;"
                  />
                  {#if folderPickerAvailable}
                    <Button type="button" onclick={pickNewVaultParentDir}>
                      Browse…
                    </Button>
                  {/if}
                  {#if newVaultParentDir}
                    <Button
                      type="button"
                      onclick={() => (newVaultParentDir = "")}
                    >
                      Reset
                    </Button>
                  {/if}
                </div>
                <Button class="rn-button-accent" onclick={createAndMount}>
                  <FolderPlus size={14} />
                  <span>Create &amp; sync</span>
                </Button>
              </div>
              <div class="rn-setting-desc">
                Creates a separate vault in the chosen directory (or Riddlenote's default folder) with no merge conflicts.
              </div>
            {:else if vaultMountMode === "merge"}
              <div class="rn-collab-alert is-warn" style="margin-top: 0.5rem;">
                Warning: All files from the shared vault will merge into your current vault. Markdown files will be merged, and non-Markdown conflicts will be kept as <code>conflict-&lt;peer&gt;-filename.ext</code>.
              </div>
              {#if scanJoinOverlaps.length > 0}
                <div class="rn-collab-alert is-warn" style="margin-top: 0.4rem;">
                  <strong>
                    {scanJoinOverlaps.some((o) => o.circular)
                      ? "Circular sync dependency detected:"
                      : "Overlapping share detected:"}
                  </strong>
                  Overlaps {scanJoinOverlaps
                    .map((o) => `"${o.share.name}" (${o.existingPath || "vault root"})`)
                    .join(", ")}. Merging will override the conflicting sync state without moving folders.
                </div>
              {/if}
              <div class="rn-row" style="margin-top: 0.5rem;">
                <Button class="rn-button-accent" onclick={createAndMount}>
                  <ArrowsClockwise size={14} />
                  <span>{scanJoinOverlaps.length > 0 ? "Override & sync" : "Merge & sync"}</span>
                </Button>
              </div>
            {:else}
              <div class="rn-row" style="width: 100%; margin-top: 0.5rem;">
                <Input
                  bind:value={mountPath}
                  placeholder="e.g. Shared/TeamVault"
                  aria-label="Subfolder path"
                />
                <Button class="rn-button-accent" onclick={createAndMount}>
                  <FolderPlus size={14} />
                  <span>{scanJoinOverlaps.length > 0 ? "Override & sync" : "Create & sync"}</span>
                </Button>
              </div>
              {#if scanJoinOverlaps.length > 0}
                <div class="rn-collab-alert is-warn" style="margin-top: 0.4rem;">
                  <strong>
                    {scanJoinOverlaps.some((o) => o.circular)
                      ? "Circular sync dependency detected:"
                      : "Overlapping share detected:"}
                  </strong>
                  Overlaps {scanJoinOverlaps
                    .map((o) => `"${o.share.name}" (${o.existingPath || "vault root"})`)
                    .join(", ")}. Confirming will override the conflicting sync state without moving folders.
                </div>
              {/if}
              <div class="rn-setting-desc">
                Syncs the shared vault into a subfolder inside your current vault.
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
              Everything from the shared folder will be merged into this folder. Nothing is deleted or overwritten.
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
            <Button onclick={() => void startScanner("join")}>
              <Camera size={14} />
              <span>Scan QR</span>
            </Button>
          {/if}
        </div>
      </div>
    </div>
  {:else}
    {#if !activeShare}
      <div class="rn-settings-group">
        <div class="rn-setting-row">
          <div>
            <div class="rn-setting-title">Start P2P Iroh Share</div>
            <div class="rn-setting-desc">
              Creates a live CRDT collaboration + file sync topic for this {req.scope}.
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
                <div style="min-width: 0; flex: 1 1 140px;">
                  <div class="rn-setting-title">
                    {getPeerDisplayName(pending.requesterNodeId, pending.requesterName)}
                  </div>
                  <div class="rn-note-path">wants to join {pending.shareName}</div>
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
                    class="rn-btn-cancel"
                    data-rn-variant="cancel"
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
              class={inviteMethod === "link" ? "rn-btn-neutral" : ""}
              title="Invite Link"
              aria-label="Invite Link"
              onclick={() => (inviteMethod = "link")}
            >
              <LinkSimple size={15} />
            </Button>
            <Button
              class={inviteMethod === "qr" ? "rn-btn-neutral" : ""}
              title="QR Code"
              aria-label="QR Code"
              onclick={() => (inviteMethod = "qr")}
            >
              <QrCode size={15} />
            </Button>
            <Button
              class={inviteMethod === "key" ? "rn-btn-neutral" : ""}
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
              Scanning connects through <strong>{deviceName}</strong> via <code>riddlenote://</code> deep link. New devices sync to all members once approved.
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
      {#if !activeShare.ownerNodeId || activeShare.ownerNodeId === collabStore.localNodeId || activeShare.peers.some((p) => p.nodeId === collabStore.localNodeId && p.role !== "viewer")}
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
          <button
            type="button"
            class="rn-icon-btn"
            title="Scan device QR code"
            aria-label="Scan device QR code"
            onclick={() => void startScanner("peer")}
          >
            <QrCode size={16} />
          </button>
          <Button class="rn-btn-neutral" data-rn-variant="neutral" onclick={() => void addPeer()}>
            Add
          </Button>
        </div>
      {/if}
      <div class="rn-settings-group">
        {#each activeShare.peers as peer (peer.nodeId)}
          {@const pStatus = collabStore.peerStatuses.find((ps) => ps.nodeId === peer.nodeId)}
          {@const isOwner = !activeShare.ownerNodeId || activeShare.ownerNodeId === collabStore.localNodeId}
          {@const isPeerOwner = peer.nodeId === activeShare.ownerNodeId}
          <div class="rn-setting-row rn-setting-col">
            <div class="rn-row" style="justify-content: space-between; width: 100%;">
              <div style="min-width: 0; flex: 1 1 140px;">
                <div class="rn-setting-title rn-row">
                  <span
                    class="rn-online-dot"
                    data-online={pStatus?.online ? "true" : "false"}
                    title={pStatus?.online ? "Online" : "Offline"}
                  ></span>
                  <span>{getPeerDisplayName(peer.nodeId, pStatus?.name || peer.name)}</span>
                </div>
                <div class="rn-note-path">
                  {peer.nodeId.slice(0, 18)}…
                  {#if pStatus?.online && pStatus.openFiles?.[activeShare.id]}
                    • editing {pStatus.openFiles[activeShare.id]}
                  {/if}
                </div>
              </div>
              <div class="rn-row">
                {#if peer.nodeId !== collabStore.localNodeId && (isOwner || activeShare.peers.some((p) => p.nodeId === collabStore.localNodeId && p.role !== "viewer"))}
                  <Button
                    title="Rescan or paste new Device ID for this device"
                    onclick={() => {
                      if (replacingPeerId === peer.nodeId) {
                        replacingPeerId = null;
                        replacePeerKey = "";
                      } else {
                        replacingPeerId = peer.nodeId;
                        replacePeerKey = "";
                      }
                    }}
                  >
                    <QrCode size={14} />
                    <span>Rescan ID</span>
                  </Button>
                {/if}
                {#if isOwner && !isPeerOwner}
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
                {:else}
                  <span class="rn-prop-chip">
                    {isPeerOwner ? "Owner" : peer.role === "editor" ? "Editor" : "Viewer"}
                  </span>
                {/if}
              </div>
            </div>

            {#if replacingPeerId === peer.nodeId}
              <div class="rn-row" style="width: 100%; flex-wrap: wrap; gap: 0.4rem; margin-top: 0.35rem;">
                <Input
                  bind:value={replacePeerKey}
                  placeholder="Paste new device ID or scan QR"
                  aria-label="New device ID"
                />
                <button
                  type="button"
                  class="rn-icon-btn"
                  title="Scan new device QR code"
                  aria-label="Scan new device QR code"
                  onclick={() => void startScanner("replace")}
                >
                  <QrCode size={16} />
                </button>
                <Button
                  class="rn-btn-neutral"
                  data-rn-variant="neutral"
                  onclick={() => void commitReplacePeerId(peer.nodeId, replacePeerKey)}
                >
                  Update ID
                </Button>
                <Button
                  onclick={() => {
                    replacingPeerId = null;
                    replacePeerKey = "";
                  }}
                >
                  Cancel
                </Button>
              </div>
            {/if}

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

      {#if visibleTrustedDevices.length > 0}
        <div class="rn-settings-group-title">Trusted devices</div>
        <div class="rn-settings-group">
          {#each visibleTrustedDevices as device (device.nodeId)}
            {@const dStatus = collabStore.peerStatuses.find((ps) => ps.nodeId === device.nodeId)}
            {@const alreadyAdded = activeShare.peers.some((p) => p.nodeId === device.nodeId)}
            {@const displayName = getPeerDisplayName(device.nodeId, dStatus?.name || device.name)}
            <div class="rn-setting-row rn-trusted-device-row">
              <div class="rn-row" style="min-width: 0; flex: 1 1 0; gap: 0.5rem;">
                <span class="rn-avatar-item is-menu">
                  <img
                    class="rn-avatar-img"
                    src={avatarDataUrl(getPeerAvatarId(device.nodeId), device.nodeId)}
                    alt={displayName}
                  />
                  <span
                    class="rn-avatar-status"
                    class:is-active={Boolean(dStatus?.online)}
                  ></span>
                </span>
                <div style="min-width: 0; flex: 1;">
                  {#if renamingDeviceId === device.nodeId}
                    <div class="rn-row" style="gap: 0.25rem;">
                      <Input
                        bind:value={deviceAliasDraft}
                        aria-label="Device alias"
                        onkeydown={(e) => {
                          if (e.key === "Enter") {
                            setPeerDisplayName(device.nodeId, deviceAliasDraft);
                            renamingDeviceId = null;
                          } else if (e.key === "Escape") {
                            renamingDeviceId = null;
                          }
                        }}
                      />
                      <Button
                        onclick={() => {
                          setPeerDisplayName(device.nodeId, deviceAliasDraft);
                          renamingDeviceId = null;
                        }}
                      >
                        <Check size={13} />
                      </Button>
                    </div>
                  {:else}
                    <div class="rn-setting-title">{displayName}</div>
                    <div class="rn-note-path">
                      {dStatus?.online ? "Online" : "Offline"} • {device.nodeId.slice(0, 14)}…
                    </div>
                  {/if}
                </div>
              </div>
              <div class="rn-row" style="gap: 0.3rem; position: relative;">
                <Button
                  class={alreadyAdded ? "" : "rn-btn-neutral"}
                  onclick={() =>
                    void pushShareToPeer(
                      vaultPath,
                      activeShare.id,
                      device.nodeId,
                      displayName
                    )}
                >
                  <UserPlus size={13} />
                  <span>{alreadyAdded ? "Re-send" : "Add"}</span>
                </Button>
                <button
                  type="button"
                  class="rn-icon-btn"
                  aria-label="Device actions"
                  title="Device actions"
                  onclick={(e) => {
                    e.stopPropagation();
                    if (trustedMenu?.nodeId === device.nodeId) {
                      trustedMenu = null;
                      return;
                    }
                    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
                    const width = 160;
                    const menuH = 84;
                    const left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8));
                    const top =
                      rect.bottom + 4 + menuH <= window.innerHeight - 8
                        ? rect.bottom + 4
                        : Math.max(8, rect.top - menuH - 4);
                    trustedMenu = {
                      nodeId: device.nodeId,
                      displayName,
                      left,
                      top,
                    };
                  }}
                >
                  <DotsThreeVertical size={15} />
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  {/if}
</div>

<Dialog
  open={scanning}
  onOpenChange={(open) => {
    if (!open) stopScanner();
  }}
>
  <DialogBackdrop />
  <DialogContent class="rn-qr-dialog">
    <div class="rn-modal-head">
      <DialogTitle>Scan QR Code</DialogTitle>
      <Button class="rn-btn-cancel" data-rn-variant="cancel" onclick={stopScanner}>
        Cancel
      </Button>
    </div>
    <video
      bind:this={videoEl}
      playsinline
      muted
      class="rn-qr-scanner-video"
    ></video>
  </DialogContent>
</Dialog>

<svelte:window onclick={() => (trustedMenu = null)} />

{#if trustedMenu}
  {@const tm = trustedMenu}
  <div
    class="rn-context-menu"
    role="menu"
    tabindex="-1"
    style={`left: ${tm.left}px; top: ${tm.top}px; width: 160px; z-index: 1500;`}
    onpointerdown={(e) => e.stopPropagation()}
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") trustedMenu = null;
    }}
  >
    <button
      type="button"
      class="rn-ctx-item"
      role="menuitem"
      onclick={() => {
        const { nodeId, displayName } = tm;
        trustedMenu = null;
        renamingDeviceId = nodeId;
        deviceAliasDraft = displayName;
      }}
    >
      <PencilSimple size={14} />
      <span>Rename</span>
    </button>
    <button
      type="button"
      class="rn-ctx-item rn-ctx-danger"
      role="menuitem"
      onclick={() => {
        const { nodeId } = tm;
        trustedMenu = null;
        void removeTrustedDevice(vaultPath, nodeId);
      }}
    >
      <Trash size={14} />
      <span>Remove</span>
    </button>
  </div>
{/if}
