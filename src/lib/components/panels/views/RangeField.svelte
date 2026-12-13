<script lang="ts">
  import {
    Slider,
    SliderControl,
    SliderIndicator,
    SliderThumb,
    SliderTrack,
    SliderValue,
  } from "@ui-sdk/svelte/slider";

  interface Props {
    label: string;
    value: number;
    min: number;
    max: number;
    step?: number;
    onchange: (value: number) => void;
  }

  let { label, value, min, max, step = 1, onchange }: Props = $props();
</script>

<div class="rn-range-field">
  <Slider
    {value}
    {min}
    {max}
    {step}
    onValueChange={(next) => {
      const numeric = Array.isArray(next) ? next[0] : next;
      if (typeof numeric === "number") onchange(numeric);
    }}
  >
    <div class="rn-range-label">
      <span>{label}</span>
      <SliderValue />
    </div>
    <SliderControl>
      <SliderTrack>
        <SliderIndicator />
        <SliderThumb aria-label={label} />
      </SliderTrack>
    </SliderControl>
  </Slider>
</div>
