<script lang="ts">
  import Eraser from '@lucide/svelte/icons/eraser'
  import PauseAll from '@lucide/svelte/icons/pause'
  import StartAll from '@lucide/svelte/icons/play'
  import Plus from '@lucide/svelte/icons/plus'
  import Search from '@lucide/svelte/icons/search'
  import X from '@lucide/svelte/icons/x'
  import { api } from '../lib/api'
  import { has, plural, t } from '../lib/i18n.svelte'
  import { periods, store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import IconButton from '../ui/IconButton.svelte'
  import Select from '../ui/Select.svelte'
  import DetailPanel from './DetailPanel.svelte'
  import DownloadList from './DownloadList.svelte'

  let searchField: HTMLInputElement
  const detail = $derived(store.get(store.detailId))
  const history = $derived(store.filter === 'completed')
  const title = $derived.by(() => {
    const [kind, id] = store.filter.split(':')
    const key = `nav.${kind}`
    if (id === undefined) return has(key) ? t(key) : ''
    if (kind === 'queue') {
      const queue = store.queues.find((queue) => String(queue.id) === id)
      return queue ? store.queueName(queue) : ''
    }
    const category = store.category(id)
    return category ? store.categoryName(category) : ''
  })
  const categories = $derived(
    store.settings.categories.map((c) => [c.id, store.categoryName(c)] as [string, string]),
  )
</script>

<main class="flex min-w-0 flex-1 flex-col">
  <div class="flex items-center gap-2 px-5 pt-4 pb-3">
    <div class="min-w-24 flex-1">
      <h1 class="truncate text-xl font-semibold">{title}</h1>
      <p class="truncate text-sm text-muted">
        {store.selected.size > 1
          ? t('list.selected', { count: store.selected.size })
          : plural('list.count', store.visible.length)}
      </p>
    </div>
    <div class="relative w-56 min-w-28 shrink">
      <Search
        size={15}
        aria-hidden
        class="pointer-events-none absolute inset-y-0 start-2.5 my-auto text-muted"
      />
      <input
        id="search"
        bind:this={searchField}
        bind:value={store.search}
        aria-label={t('list.search')}
        placeholder={t('list.search')}
        class="field px-8!"
      />
      {#if store.search}
        <IconButton
          icon={X}
          size={14}
          label={t('list.clearSearch')}
          class="absolute inset-y-0 end-1 my-auto size-6!"
          onclick={() => {
            store.search = ''
            searchField.focus()
          }}
        />
      {/if}
    </div>
    <IconButton
      icon={StartAll}
      label={t('action.startAll')}
      disabled={!store.counts.has('paused')}
      onclick={() => store.run(api.startAll)}
    />
    <IconButton
      icon={PauseAll}
      label={t('action.pauseAll')}
      disabled={!store.counts.has('active') && !store.counts.has('waiting')}
      onclick={() => store.run(api.pauseAll)}
    />
    <Button kind="primary" onclick={() => store.addFromClipboard()}>
      <Plus size={16} aria-hidden />{t('action.add')}
    </Button>
  </div>
  {#if history && store.counts.has('completed')}
    <div class="flex items-center gap-2 px-5 pb-3">
      <Select
        aria-label={t('history.period')}
        class="w-36"
        value={store.historyPeriod}
        options={periods.map((period) => [period, t(`history.period.${period}`)])}
        onchange={(period) => (store.historyPeriod = period)}
      />
      <Select
        aria-label={t('history.category')}
        class="w-40"
        value={store.historyCategory}
        options={[['', t('history.category.any')], ...categories]}
        onchange={(category) => (store.historyCategory = category)}
      />
      <div class="flex-1"></div>
      <!-- Clears what is shown, so the filters choose what to keep. -->
      <Button
        kind="quiet"
        disabled={!store.visible.length}
        onclick={() =>
          (store.panel = { name: 'remove', ids: store.visible.map((item) => item.id) })}
      >
        <Eraser size={15} aria-hidden />{t('action.clear')}
      </Button>
    </div>
  {/if}
  <DownloadList />
</main>
{#if detail}{#key detail.id}<DetailPanel item={detail} />{/key}{/if}
