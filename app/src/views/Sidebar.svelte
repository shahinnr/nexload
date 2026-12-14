<script lang="ts">
  import Archive from '@lucide/svelte/icons/archive'
  import ArrowDownToLine from '@lucide/svelte/icons/arrow-down-to-line'
  import Check from '@lucide/svelte/icons/circle-check'
  import CirclePause from '@lucide/svelte/icons/circle-pause'
  import CircleX from '@lucide/svelte/icons/circle-x'
  import Layers from '@lucide/svelte/icons/layers'
  import Settings from '@lucide/svelte/icons/settings'
  import { fileTypes } from '../lib/files'
  import { number, speed, t } from '../lib/i18n.svelte'
  import { store, type Filter } from '../lib/store.svelte'
  import { typeIcons } from './icons'

  const states = [
    ['all', Layers],
    ['active', ArrowDownToLine],
    ['paused', CirclePause],
    ['completed', Check],
    ['failed', CircleX],
  ] as const

  const types = $derived(fileTypes.filter((type) => store.counts.has(type)))
</script>

{#snippet entry(filter: Filter, text: string, Icon: typeof Archive)}
  {@const chosen = store.filter === filter}
  <button
    type="button"
    aria-current={chosen ? 'page' : undefined}
    class="relative flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-start transition-colors {chosen
      ? 'bg-press font-medium'
      : 'text-muted hover:bg-hover hover:text-text'}"
    onclick={() => (store.filter = filter)}
  >
    {#if chosen}<span class="absolute inset-y-2 start-0 w-[3px] rounded-full bg-accent"></span>{/if}
    <Icon size={16} aria-hidden class={chosen ? 'text-accent' : ''} />
    <span class="flex-1 truncate">{text}</span>
    <span class="text-xs text-muted tabular-nums">
      {store.counts.has(filter) ? number(store.counts.get(filter)!) : ''}
    </span>
  </button>
{/snippet}

<nav aria-label={t('nav.label')} class="flex w-52 shrink-0 flex-col overflow-y-auto px-2 pt-1 pb-2">
  <div class="space-y-0.5">
    {#each states as [filter, Icon] (filter)}
      {@render entry(filter, t(`nav.${filter}`), Icon)}
    {/each}
  </div>
  {#if types.length}
    <h2 class="px-2.5 pt-5 pb-1.5 text-xs font-medium text-muted">{t('nav.types')}</h2>
    <div class="space-y-0.5">
      {#each types as type (type)}
        {@render entry(type, t(`type.${type}`), typeIcons[type])}
      {/each}
    </div>
  {/if}
  <div class="flex-1"></div>
  {#if store.speed > 0}
    <p class="flex items-center gap-2 px-2.5 pb-2 text-sm tabular-nums" aria-live="off">
      <ArrowDownToLine size={14} class="text-accent" aria-hidden />{speed(store.speed)}
    </p>
  {/if}
  <button
    type="button"
    class="flex h-8 w-full shrink-0 items-center gap-2.5 rounded-lg px-2.5 text-muted transition-colors hover:bg-hover hover:text-text"
    onclick={() => (store.panel = { name: 'settings', page: 'general' })}
  >
    <Settings size={16} aria-hidden />{t('action.settings')}
  </button>
</nav>
