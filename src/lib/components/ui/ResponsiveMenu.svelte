<script lang="ts">
  import type { Snippet } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import {
    Drawer,
    DrawerBackdrop,
    DrawerContent,
    DrawerTitle,
  } from "@ui-sdk/svelte/drawer";
  import { Menu, MenuContent } from "@ui-sdk/svelte/menu";

  interface Props {
    open: boolean;
    anchor?: { x: number; y: number } | null;
    title?: string;
    menuClass?: string;
    menuStyle?: string;
    onOpenChange?: (open: boolean) => void;
    children: Snippet<[boolean]>;
  }

  let {
    open = $bindable(false),
    anchor = null,
    title = "Actions",
    menuClass = "rn-context-menu",
    menuStyle,
    onOpenChange,
    children,
  }: Props = $props();

  const narrowMq = new MediaQuery("(max-width: 768px)");
  const isSmallScreen = $derived(narrowMq.current);

  function handleOpenChange(next: boolean) {
    open = next;
    onOpenChange?.(next);
  }
</script>

{#if isSmallScreen}
  <Drawer open={open} onOpenChange={handleOpenChange}>
    <DrawerBackdrop />
    <DrawerContent class="rn-ui-drawer-sheet">
      <div data-slot="grip" aria-hidden="true"></div>
      <DrawerTitle class="rn-ui-drawer-title">{title}</DrawerTitle>
      <div class="rn-ui-drawer-body">
        {@render children(true)}
      </div>
    </DrawerContent>
  </Drawer>
{:else if open}
  <Menu open={true} onOpenChange={handleOpenChange}>
    <MenuContent
      anchor={anchor ?? undefined}
      class={menuClass}
      style={menuStyle}
    >
      {@render children(false)}
    </MenuContent>
  </Menu>
{/if}
