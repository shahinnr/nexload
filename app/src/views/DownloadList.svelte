<script lang="ts">
  import ArrowDown from '@lucide/svelte/icons/arrow-down-to-line'
  import ArrowUp from '@lucide/svelte/icons/arrow-up-to-line'
  import Copy from '@lucide/svelte/icons/copy'
  import Download from '@lucide/svelte/icons/download'
  import ExternalLink from '@lucide/svelte/icons/external-link'
  import Folder from '@lucide/svelte/icons/folder-open'
  import Link from '@lucide/svelte/icons/link'
  import ListEnd from '@lucide/svelte/icons/list-end'
  import PanelRight from '@lucide/svelte/icons/panel-right'
  import Pause from '@lucide/svelte/icons/pause'
  import Play from '@lucide/svelte/icons/play'
  import RotateCcw from '@lucide/svelte/icons/rotate-ccw'
  import SearchX from '@lucide/svelte/icons/search-x'
  import Trash from '@lucide/svelte/icons/trash-2'
  import { api } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Menu, { type MenuItem } from '../ui/Menu.svelte'
  import Row from './Row.svelte'

  /** Matches the height of `Row`. */
  const ROW = 64
  /** Rows drawn outside of the visible part, so that fast scrolling shows no gaps. */
  const SPARE = 6

  let viewport: HTMLElement
  let top = $state(0)
  let height = $state(0)
  let menu = $state.raw<{ x: number; y: number; id: number } | null>(null)

  const first = $derived(Math.max(0, Math.floor(top / ROW) - SPARE))
  const shown = $derived(store.visible.slice(first, Math.ceil((top + height) / ROW) + SPARE))

  // A different filter starts at the top.
  $effect(() => {
    void [store.filter, store.search, store.historyPeriod, store.historyCategory]
    viewport.scrollTop = 0
  })

  function openMenu(event: MouseEvent, id: number) {
    event.preventDefault()
    if (!store.selected.has(id)) store.select(id)
    menu = { x: event.clientX, y: event.clientY, id }
  }

  function menuItems(id: number): MenuItem[] {
    const item = store.get(id)
    if (!item) return []
    const { state } = item.info
    const ids = store.targets(id)
    const remove: MenuItem = {
      label: t('action.remove'),
      icon: Trash,
      danger: true,
      apart: true,
      run: () => (store.panel = { name: 'remove', ids }),
    }
    const items = ids.flatMap((id) => store.get(id) ?? [])
    const waiting = items.filter((i) => i.info.state === 'waiting').map((i) => i.id)
    const unfinished = items.filter((i) => i.info.state !== 'completed')
    const others = store.queues.filter(({ id }) => unfinished.some((i) => i.info.queue !== id))
    const queueItems: MenuItem[] = []
    if (waiting.length) {
      queueItems.push(
        {
          label: t('action.startNow'),
          icon: Play,
          apart: true,
          run: () => void store.run(() => api.startNow(waiting)),
        },
        {
          label: t('action.first'),
          icon: ArrowUp,
          run: () => void store.run(() => api.setPlace(waiting, true)),
        },
        {
          label: t('action.last'),
          icon: ArrowDown,
          run: () => void store.run(() => api.setPlace(waiting, false)),
        },
      )
    }
    others.forEach((queue, i) =>
      queueItems.push({
        label: t('action.toQueue', { name: store.queueName(queue) }),
        icon: ListEnd,
        apart: i === 0,
        run: () =>
          void store.run(() =>
            api.setQueue(
              unfinished.map((item) => item.id),
              queue.id,
            ),
          ),
      }),
    )
    const switchItem: MenuItem = item.busy
      ? { label: t('action.pause'), icon: Pause, run: () => void store.run(() => api.pause(ids)) }
      : {
          label: t(state === 'failed' ? 'action.retry' : 'action.resume'),
          icon: Play,
          run: () => void store.toggle(ids),
        }
    if (ids.length > 1) {
      return [...(unfinished.length ? [switchItem] : []), ...queueItems, remove]
    }
    const entries: MenuItem[] = []
    if (state === 'completed') {
      const run = () => void store.run(() => api.openFile(id))
      entries.push({ label: t('action.open'), icon: ExternalLink, run })
    } else {
      entries.push(switchItem)
    }
    entries.push(
      {
        label: t('action.openFolder'),
        icon: Folder,
        run: () => void store.run(() => api.openFolder(id)),
      },
      { label: t('action.details'), icon: PanelRight, run: () => void store.openDetails(id) },
      ...queueItems,
      {
        label: t('action.copyLink'),
        icon: Copy,
        apart: true,
        run: () => void store.copyLink(id),
      },
    )
    if (state !== 'completed') {
      const run = () => (store.panel = { name: 'refresh', id })
      entries.push({ label: t('action.refresh'), icon: Link, run })
    }
    const run = () => (store.panel = { name: 'restart', id })
    entries.push({ label: t('action.restart'), icon: RotateCcw, run }, remove)
    return entries
  }

  function moveTo(index: number, extend: boolean) {
    const item = store.visible[Math.max(0, Math.min(index, store.visible.length - 1))]
    if (!item) return
    store.select(item.id, extend ? 'toggle' : 'only')
    if (extend) store.selected.add(item.id)
    const at = store.visible.indexOf(item) * ROW
    if (at < viewport.scrollTop) viewport.scrollTop = at
    else if (at + ROW > viewport.scrollTop + height) viewport.scrollTop = at + ROW - height
  }

  function onkeydown(event: KeyboardEvent) {
    const at = store.visible.findIndex((item) => item.id === store.current)
    const page = Math.max(1, Math.floor(height / ROW) - 1)
    const to = {
      ArrowDown: at + 1,
      ArrowUp: at < 0 ? 0 : at - 1,
      PageDown: at + page,
      PageUp: at - page,
      Home: 0,
      End: store.visible.length - 1,
    }[event.key]
    if (to !== undefined) moveTo(to, event.shiftKey)
    else if (event.key === 'a' && event.ctrlKey) store.selectAll()
    else if (event.key === 'Delete' && store.selected.size) {
      store.panel = { name: 'remove', ids: [...store.selected] }
    } else if (store.current === null) return
    else if (event.key === 'Enter') store.activate(store.current)
    else if (event.key === ' ') void store.toggle(store.targets(store.current))
    else if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) {
      const row = document.getElementById(`row-${store.current}`)?.getBoundingClientRect()
      if (row) menu = { x: row.left + row.width / 2, y: row.top + ROW / 2, id: store.current }
    } else return
    event.preventDefault()
  }
</script>

<div class="relative flex min-h-0 flex-1 flex-col">
  <div
    bind:this={viewport}
    bind:clientHeight={height}
    onscroll={() => (top = viewport.scrollTop)}
    role="grid"
    tabindex="0"
    aria-label={t('list.label')}
    aria-multiselectable="true"
    aria-rowcount={store.visible.length}
    aria-activedescendant={store.current === null ? undefined : `row-${store.current}`}
    {onkeydown}
    class="group/list relative min-h-0 flex-1 overflow-y-auto px-2 pb-2 outline-none"
  >
    <div class="relative" style:height="{store.visible.length * ROW}px">
      <div class="absolute inset-x-0" style:transform="translateY({first * ROW}px)">
        {#each shown as item, i (item.id)}
          <Row {item} index={first + i} onmenu={(e) => openMenu(e, item.id)} />
        {/each}
      </div>
    </div>
  </div>
  {#if !store.visible.length}
    <div class="absolute inset-0 flex flex-col items-center justify-center gap-1 p-8 text-center">
      {#if store.list.length}
        <SearchX size={32} strokeWidth={1.4} class="mb-3 text-muted" aria-hidden />
        <p class="text-lg font-semibold">{t('list.noMatch.title')}</p>
        <p class="text-muted">{t('list.noMatch.text')}</p>
      {:else}
        <Download size={32} strokeWidth={1.4} class="mb-3 text-accent" aria-hidden />
        <p class="text-lg font-semibold">{t('list.empty.title')}</p>
        <p class="mb-4 text-muted">{t('list.empty.text')}</p>
        <Button kind="primary" onclick={() => store.addFromClipboard()}>{t('action.add')}</Button>
      {/if}
    </div>
  {/if}
</div>

{#if menu}
  {#key menu}
    <Menu
      items={menuItems(menu.id)}
      x={menu.x}
      y={menu.y}
      label={t('action.more')}
      onclose={() => {
        menu = null
        // Not if the chosen action opened something else.
        if (!store.panel) viewport.focus()
      }}
    />
  {/key}
{/if}
