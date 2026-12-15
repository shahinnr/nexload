<script lang="ts">
  import Folder from '@lucide/svelte/icons/folder-open'
  import Link from '@lucide/svelte/icons/link'
  import Pause from '@lucide/svelte/icons/pause'
  import Play from '@lucide/svelte/icons/play'
  import RotateCcw from '@lucide/svelte/icons/rotate-ccw'
  import { api } from '../lib/api'
  import { host } from '../lib/files'
  import { speed, t } from '../lib/i18n.svelte'
  import { store, type Item } from '../lib/store.svelte'
  import IconButton from '../ui/IconButton.svelte'
  import Progress from '../ui/Progress.svelte'
  import { categoryIcon } from './icons'
  import { amount, problem, status, tone } from './status'

  let { item, index, onmenu }: { item: Item; index: number; onmenu: (e: MouseEvent) => void } =
    $props()

  const selected = $derived(store.selected.has(item.id))
  const Icon = $derived(categoryIcon(item.category))
  const look = $derived(tone(item))
  const text = {
    accent: 'text-muted',
    good: 'text-good',
    warn: 'text-warn',
    bad: 'text-bad',
    muted: 'text-muted',
  }

  function onclick(event: MouseEvent) {
    store.select(item.id, event.shiftKey ? 'range' : event.ctrlKey ? 'toggle' : 'only')
  }
</script>

<!-- The list handles the keyboard. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_interactive_supports_focus -->
<div
  id="row-{item.id}"
  role="row"
  aria-rowindex={index + 1}
  aria-selected={selected}
  {onclick}
  ondblclick={() => store.activate(item.id)}
  oncontextmenu={onmenu}
  class="group @container flex h-16 items-center gap-3 rounded-xl px-3 {selected
    ? 'bg-accent-soft'
    : 'hover:bg-hover'} {store.current === item.id
    ? 'group-focus-visible/list:outline-2 group-focus-visible/list:-outline-offset-2 group-focus-visible/list:outline-accent'
    : ''}"
>
  <span
    role="gridcell"
    class="flex size-9 shrink-0 items-center justify-center rounded-[10px] bg-press text-muted"
  >
    <Icon size={18} aria-label={store.categoryName(store.category(item.category)!)} />
  </span>
  <div role="gridcell" class="min-w-0 flex-1">
    <div class="flex items-baseline gap-3">
      <p dir="auto" title={item.info.name} class="min-w-0 truncate font-medium">{item.info.name}</p>
      <span class="hidden truncate text-xs text-muted @lg:inline" dir="ltr">{host(item.info.url)}</span>
    </div>
    {#if item.info.state !== 'completed'}
      <div class="py-1.5">
        <Progress
          value={item.active && item.total === null ? null : (item.fraction ?? 0)}
          tone={look}
          label={item.info.name}
        />
      </div>
    {/if}
    <div class="flex gap-3 text-xs tabular-nums">
      <span class="shrink-0 text-muted">{amount(item)}</span>
      <span class="min-w-0 truncate {text[look]}">
        {problem(item) ?? status(item)}
      </span>
    </div>
  </div>
  <!-- A fixed width, so that all progress bars end at the same place. -->
  <div role="gridcell" class="flex w-28 shrink-0 items-center justify-end">
    {#if item.active && item.speed}
      <span class="pe-1 font-medium whitespace-nowrap tabular-nums group-hover:hidden">{speed(item.speed)}</span>
    {/if}
    <div
      class="flex gap-0.5 opacity-0 group-hover:opacity-100 {item.active && item.speed
        ? 'hidden group-hover:flex'
        : ''}"
    >
      {#if item.info.state === 'waiting'}
        <IconButton
          tabindex={-1}
          icon={Play}
          label={t('action.startNow')}
          onclick={(e) => {
            e.stopPropagation()
            void store.run(() => api.startNow([item.id]))
          }}
        />
      {/if}
      {#if item.busy}
        <IconButton
          tabindex={-1}
          icon={Pause}
          label={t('action.pause')}
          onclick={(e) => {
            e.stopPropagation()
            void store.run(() => api.pause([item.id]))
          }}
        />
      {:else if item.info.error?.kind === 'link_expired' && !item.info.planned}
        <IconButton
          tabindex={-1}
          icon={Link}
          label={t('action.refresh')}
          onclick={(e) => {
            e.stopPropagation()
            store.panel = { name: 'refresh', id: item.id }
          }}
        />
      {:else if item.info.state !== 'completed'}
        <IconButton
          tabindex={-1}
          icon={item.info.state === 'failed' ? RotateCcw : Play}
          label={t(item.info.state === 'failed' ? 'action.retry' : 'action.resume')}
          onclick={(e) => {
            e.stopPropagation()
            void store.run(() => api.start([item.id]))
          }}
        />
      {/if}
      <IconButton
        tabindex={-1}
        icon={Folder}
        label={t('action.openFolder')}
        onclick={(e) => {
          e.stopPropagation()
          void store.run(() => api.openFolder(item.id))
        }}
      />
    </div>
  </div>
</div>
