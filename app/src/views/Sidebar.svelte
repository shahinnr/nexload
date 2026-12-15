<script lang="ts">
  import ArrowDownToLine from '@lucide/svelte/icons/arrow-down-to-line'
  import ChartColumn from '@lucide/svelte/icons/chart-column'
  import Check from '@lucide/svelte/icons/circle-check'
  import CirclePause from '@lucide/svelte/icons/circle-pause'
  import CircleX from '@lucide/svelte/icons/circle-x'
  import Gift from '@lucide/svelte/icons/gift'
  import Hourglass from '@lucide/svelte/icons/hourglass'
  import Layers from '@lucide/svelte/icons/layers'
  import ListOrdered from '@lucide/svelte/icons/list-ordered'
  import Pause from '@lucide/svelte/icons/pause'
  import Pencil from '@lucide/svelte/icons/pencil'
  import Play from '@lucide/svelte/icons/play'
  import Settings from '@lucide/svelte/icons/settings'
  import { api } from '../lib/api'
  import { number, speed, t } from '../lib/i18n.svelte'
  import { states, store, type Filter } from '../lib/store.svelte'
  import IconButton from '../ui/IconButton.svelte'
  import { categoryIcon } from './icons'

  const stateIcons = {
    all: Layers,
    active: ArrowDownToLine,
    waiting: Hourglass,
    paused: CirclePause,
    completed: Check,
    failed: CircleX,
  }

  const categories = $derived(
    store.settings.categories.filter(({ id }) => store.counts.has(`category:${id}`)),
  )
</script>

{#snippet entry(filter: Filter, text: string, Icon: typeof Layers)}
  {@const chosen = store.page === 'list' && store.filter === filter}
  <button
    type="button"
    aria-current={chosen ? 'page' : undefined}
    class="relative flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-start transition-colors {chosen
      ? 'bg-press font-medium'
      : 'text-muted hover:bg-hover hover:text-text'}"
    onclick={() => store.show(filter)}
  >
    {#if chosen}<span class="absolute inset-y-2 start-0 w-[3px] rounded-full bg-accent"></span>{/if}
    <Icon size={16} aria-hidden class={chosen ? 'text-accent' : ''} />
    <span class="flex-1 truncate">{text}</span>
    <span class="text-xs text-muted tabular-nums">
      {store.counts.has(filter) ? number(store.counts.get(filter)!) : ''}
    </span>
  </button>
{/snippet}

<nav aria-label={t('nav.label')} class="flex w-52 shrink-0 flex-col px-2 pt-1 pb-2">
  <div class="-me-2 min-h-0 flex-1 overflow-y-auto pe-2">
    <div class="space-y-0.5">
      {#each states as state (state)}
        {@render entry(state, t(`nav.${state}`), stateIcons[state])}
      {/each}
    </div>
    {#if categories.length}
      <h2 class="px-2.5 pt-5 pb-1.5 text-xs font-medium text-muted">{t('nav.types')}</h2>
      <div class="space-y-0.5">
        {#each categories as category (category.id)}
          {@render entry(
            `category:${category.id}`,
            store.categoryName(category),
            categoryIcon(category.id),
          )}
        {/each}
      </div>
    {/if}
    <div class="flex items-end justify-between pt-3.5 pb-0.5 ps-2.5">
      <h2 class="pb-1 text-xs font-medium text-muted">{t('nav.queues')}</h2>
      <IconButton
        icon={Pencil}
        size={13}
        class="size-6!"
        label={t('nav.queues.edit')}
        onclick={() => (store.panel = { name: 'settings', page: 'queues' })}
      />
    </div>
    <ul class="space-y-0.5 pb-3">
      {#each store.queues as queue (queue.id)}
        {@const name = store.queueName(queue)}
        <li class="flex items-center gap-0.5">
          <div class="min-w-0 flex-1">{@render entry(`queue:${queue.id}`, name, ListOrdered)}</div>
          <IconButton
            icon={queue.running ? Pause : Play}
            size={14}
            class="size-7! {queue.running ? '' : 'text-accent!'}"
            label={t(queue.running ? 'queue.stop' : 'queue.start', { name })}
            onclick={() => store.run(() => api.runQueue(queue.id, !queue.running))}
          />
        </li>
      {/each}
    </ul>
  </div>
  {#if store.speed > 0}
    <p class="flex items-center gap-2 px-2.5 pt-2 pb-2 text-sm tabular-nums" aria-live="off">
      <ArrowDownToLine size={14} class="text-accent" aria-hidden />{speed(store.speed)}
    </p>
  {/if}
  {#if store.update.version}
    <button
      type="button"
      class="mb-1 flex min-h-8 w-full shrink-0 items-center gap-2.5 rounded-lg bg-accent-soft px-2.5 py-1.5 text-start text-sm text-accent"
      onclick={() => (store.panel = { name: 'settings', page: 'advanced' })}
    >
      <Gift size={16} class="shrink-0" aria-hidden />
      {t('update.available', { version: store.update.version })}
    </button>
  {/if}
  <button
    type="button"
    aria-current={store.page === 'statistics' ? 'page' : undefined}
    class="flex h-8 w-full shrink-0 items-center gap-2.5 rounded-lg px-2.5 transition-colors {store.page ===
    'statistics'
      ? 'bg-press font-medium'
      : 'text-muted hover:bg-hover hover:text-text'}"
    onclick={() => (store.page = 'statistics')}
  >
    <ChartColumn size={16} aria-hidden class={store.page === 'statistics' ? 'text-accent' : ''} />
    {t('nav.statistics')}
  </button>
  <button
    type="button"
    class="flex h-8 w-full shrink-0 items-center gap-2.5 rounded-lg px-2.5 text-muted transition-colors hover:bg-hover hover:text-text"
    onclick={() => (store.panel = { name: 'settings', page: 'general' })}
  >
    <Settings size={16} aria-hidden />{t('action.settings')}
  </button>
</nav>
