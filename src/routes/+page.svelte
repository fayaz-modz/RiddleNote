<script lang="ts">
  import { onMount } from "svelte";
  import { getAppConfig } from "$lib/api/vault";
  import Onboarding from "$lib/components/Onboarding.svelte";
  import Workspace from "$lib/components/Workspace.svelte";
  import type { AppConfig } from "$lib/types";

  let config = $state<AppConfig | null>(null);
  let loadError = $state("");

  onMount(async () => {
    try {
      config = await getAppConfig();
    } catch (e) {
      loadError = String(e);
    }
  });
</script>

<main id="rn-app">
  {#if loadError}
    <div style="padding: 2rem;">
      <div class="rn-error-banner" role="alert">
        Failed to initialize RiddleNote: {loadError}
      </div>
    </div>
  {:else if !config}
    <div style="flex: 1; display: grid; place-items: center; color: var(--ui-muted-foreground);">
      Loading RiddleNote…
    </div>
  {:else if !config.activeVaultPath || !config.sync.onboardingCompleted}
    <Onboarding {config} onComplete={(next) => (config = next)} />
  {:else}
    {#key config.activeVaultPath}
      <Workspace {config} onConfigChange={(next) => (config = next)} />
    {/key}
  {/if}
</main>
