<script lang="ts">
  import "@ui-sdk/core/web.css";
  import "katex/dist/katex.min.css";
  import "$lib/styles/riddlenote.css";

  let { children } = $props();
</script>

{@render children()}
