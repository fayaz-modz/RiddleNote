<script lang="ts">
  import DatabaseGrid from "./DatabaseGrid.svelte";

  interface Props {
    vaultPath: string;
    dbRelPath: string;
    tableRef?: string;
    onLayout?: () => void;
  }

  let { vaultPath, dbRelPath, tableRef = "", onLayout }: Props = $props();
</script>

<DatabaseGrid {vaultPath} relPath={dbRelPath} {tableRef} embedded {onLayout} />
