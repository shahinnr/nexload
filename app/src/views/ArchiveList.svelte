<script lang="ts">
  import type { AddForm } from '../lib/addform.svelte'
  import { size, t } from '../lib/i18n.svelte'

  let { form }: { form: AddForm } = $props()

  const entries = $derived(form.entries ?? [])
  const possible = $derived(entries.filter((e) => !e.problem))
  const total = $derived(
    possible.reduce((sum, e) => sum + (form.chosen.has(e.name) ? e.compressedSize : 0), 0),
  )

  function choose(names: string[], on: boolean) {
    const chosen = new Set(form.chosen)
    names.forEach((name) => (on ? chosen.add(name) : chosen.delete(name)))
    form.chosen = chosen
  }
</script>

<div class="overflow-hidden rounded-xl border border-line">
  <label class="flex items-center gap-2.5 border-b border-line bg-hover px-3 py-2 text-sm">
    <input
      type="checkbox"
      class="size-4 accent-accent-fill"
      checked={form.chosen.size === possible.length && possible.length > 0}
      indeterminate={form.chosen.size > 0 && form.chosen.size < possible.length}
      onchange={(e) => choose(possible.map((p) => p.name), e.currentTarget.checked)}
    />
    <span class="flex-1">{t('add.archive.all')}</span>
    <span class="text-muted tabular-nums">
      {t('add.archive.selected', {
        count: form.chosen.size,
        total: entries.length,
        size: size(total),
      })}
    </span>
  </label>
  <ul class="max-h-52 overflow-y-auto py-1">
    {#each entries as entry (entry.name)}
      <!-- Archives can have thousands of files; the browser skips those out of sight. -->
      <li class="[contain-intrinsic-size:auto_2rem] [content-visibility:auto]">
        <label
          class="flex h-8 items-center gap-2.5 px-3 text-sm hover:bg-hover {entry.problem
            ? 'opacity-50'
            : ''}"
          title={entry.problem ? t(`add.archive.${entry.problem}`) : entry.name}
        >
          <input
            type="checkbox"
            class="size-4 accent-accent-fill"
            disabled={entry.problem !== null}
            checked={form.chosen.has(entry.name)}
            onchange={(e) => choose([entry.name], e.currentTarget.checked)}
          />
          <span dir="auto" class="text-side min-w-0 flex-1 truncate">{entry.name}</span>
          <span class="text-muted tabular-nums">{size(entry.size)}</span>
        </label>
      </li>
    {/each}
  </ul>
</div>
