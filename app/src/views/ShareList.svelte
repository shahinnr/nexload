<script lang="ts">
  import { percent, size } from '../lib/i18n.svelte'

  interface Props {
    title: string
    /** Names and bytes, most first. */
    entries: [string, number][]
    /** What the shares are of, if the list is not complete. */
    whole?: number
  }
  let { title, entries, whole }: Props = $props()
  const sum = $derived(
    Math.max(
      whole ?? 0,
      entries.reduce((sum, [, bytes]) => sum + bytes, 0),
      1,
    ),
  )
</script>

<section class="min-w-0">
  <h2 class="mb-3 font-medium">{title}</h2>
  <ul class="space-y-3">
    {#each entries as [name, bytes] (name)}
      <li>
        <p class="flex items-baseline justify-between gap-3">
          <span dir="auto" class="truncate" title={name}>{name}</span>
          <span class="shrink-0 text-sm text-muted tabular-nums">
            {size(bytes)} · {percent(bytes / sum)}
          </span>
        </p>
        <div class="mt-1.5 h-1.5 rounded-full bg-accent-soft">
          <!-- One hue for all: the length tells how much, and the name whose it is. -->
          <div
            class="h-full min-w-1.5 rounded-full bg-accent"
            style:width="{(bytes / sum) * 100}%"
          ></div>
        </div>
      </li>
    {/each}
  </ul>
</section>
