<script lang="ts">
  import { percent, t } from '../lib/i18n.svelte'
  import { cells } from '../lib/segments'
  import type { Segment } from '../lib/types'

  interface Props {
    segments: Segment[]
    total: number | null
    fraction: number
    connections: number
    complete: boolean
  }
  let { segments, total, fraction, connections, complete }: Props = $props()

  const COUNT = 24 * 7
  const map = $derived(
    complete
      ? Array.from({ length: COUNT }, () => ({ done: 1, active: false }))
      : cells(segments, total ?? 0, COUNT),
  )
</script>

<!-- Each square is an equal part of the file, from its beginning to its end. -->
<div
  role="img"
  aria-label={t('detail.parts.label', { percent: percent(fraction), connections })}
  class="grid gap-[3px]"
  style:grid-template-columns="repeat(24, 1fr)"
>
  {#each map as cell, i (i)}
    <div class="aspect-square overflow-hidden rounded-[3px] bg-press">
      <div
        class="size-full rounded-[3px] {complete ? 'bg-good' : 'bg-accent'} {cell.active
          ? 'animate-pulse outline-2 -outline-offset-1 outline-accent'
          : ''}"
        style:opacity={cell.active ? Math.max(0.35, cell.done) : cell.done}
      ></div>
    </div>
  {/each}
</div>
