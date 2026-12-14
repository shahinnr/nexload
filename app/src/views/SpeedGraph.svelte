<script lang="ts">
  import { speed, t } from '../lib/i18n.svelte'

  let { speeds }: { speeds: number[] } = $props()

  /** Seconds shown. */
  const SPAN = 120
  const HEIGHT = 72

  const peak = $derived(Math.max(...speeds, 1))
  const average = $derived(
    speeds.length ? speeds.reduce((sum, s) => sum + s, 0) / speeds.length : 0,
  )
  // A longer download shows its last two minutes; a short one uses the full width.
  const recent = $derived(speeds.slice(-SPAN))
  const line = $derived.by(() => {
    const width = Math.max(recent.length - 1, 20)
    const high = Math.max(...recent, 1)
    return recent
      .map((s, i) => `${(i / width) * 100},${(HEIGHT - 2 - (s / high) * (HEIGHT - 6)).toFixed(1)}`)
      .join(' ')
  })
  const end = $derived((Math.max(recent.length - 1, 0) / Math.max(recent.length - 1, 20)) * 100)
</script>

<!-- Time runs from left to right in every language, like in other charts. -->
<svg
  viewBox="0 0 100 {HEIGHT}"
  preserveAspectRatio="none"
  aria-hidden="true"
  class="block h-[72px] w-full text-accent"
>
  <line
    x1="0"
    x2="100"
    y1={HEIGHT - 0.5}
    y2={HEIGHT - 0.5}
    stroke="var(--line)"
    vector-effect="non-scaling-stroke"
  />
  {#if recent.length > 1}
    <polygon points="0,{HEIGHT} {line} {end},{HEIGHT}" fill="var(--accent-soft)" />
    <polyline
      points={line}
      fill="none"
      stroke="currentColor"
      stroke-width="1.75"
      stroke-linejoin="round"
      vector-effect="non-scaling-stroke"
    />
  {/if}
</svg>
<dl class="mt-2 flex gap-5 text-xs text-muted">
  <div class="flex gap-1.5">
    <dt>{t('detail.average')}</dt>
    <dd class="text-text tabular-nums">{speed(average)}</dd>
  </div>
  <div class="flex gap-1.5">
    <dt>{t('detail.peak')}</dt>
    <dd class="text-text tabular-nums">{speed(speeds.length ? peak : 0)}</dd>
  </div>
</dl>
