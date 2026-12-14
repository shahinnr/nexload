<script lang="ts">
  import ChartColumn from '@lucide/svelte/icons/chart-column'
  import ClipboardList from '@lucide/svelte/icons/clipboard-list'
  import Gauge from '@lucide/svelte/icons/gauge'
  import ListPlus from '@lucide/svelte/icons/list-plus'
  import Moon from '@lucide/svelte/icons/moon'
  import Pause from '@lucide/svelte/icons/pause'
  import Play from '@lucide/svelte/icons/play'
  import Plus from '@lucide/svelte/icons/plus'
  import Search from '@lucide/svelte/icons/search'
  import Settings from '@lucide/svelte/icons/settings'
  import Sparkles from '@lucide/svelte/icons/sparkles'
  import Sun from '@lucide/svelte/icons/sun'
  import SunMoon from '@lucide/svelte/icons/sun-moon'
  import { api } from '../lib/api'
  import { speed, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Settings as Values } from '../lib/types'
  import { categoryIcon } from './icons'

  let { onclose }: { onclose: () => void } = $props()

  interface Entry {
    id: string
    text: string
    icon: typeof Plus
    keys?: string
    run: () => void
  }

  const MB = 1 << 20
  let query = $state('')
  let chosen = $state(0)

  const save = (change: Partial<Values>) => () => void store.saveSettings(change)

  const commands = $derived.by((): Entry[] => {
    const { theme, limitSpeed, smartMode, watchClipboard } = store.settings
    const entries: Entry[] = [
      {
        id: 'add',
        text: t('action.add'),
        icon: Plus,
        keys: 'Ctrl N',
        run: () => void store.addFromClipboard(),
      },
      {
        id: 'many',
        text: t('action.addMany'),
        icon: ListPlus,
        run: () => (store.panel = { name: 'batch', text: '' }),
      },
      {
        id: 'start',
        text: t('action.startAll'),
        icon: Play,
        run: () => void store.run(api.startAll),
      },
      {
        id: 'pause',
        text: t('action.pauseAll'),
        icon: Pause,
        run: () => void store.run(api.pauseAll),
      },
      ...store.queues.map((queue) => ({
        id: `queue${queue.id}`,
        text: t(queue.running ? 'queue.stop' : 'queue.start', { name: store.queueName(queue) }),
        icon: queue.running ? Pause : Play,
        run: () => void store.run(() => api.runQueue(queue.id, !queue.running)),
      })),
      {
        id: 'statistics',
        text: t('nav.statistics'),
        icon: ChartColumn,
        run: () => (store.page = 'statistics'),
      },
      {
        id: 'settings',
        text: t('action.settings'),
        icon: Settings,
        keys: 'Ctrl ,',
        run: () => (store.panel = { name: 'settings', page: 'general' }),
      },
      {
        id: 'smart',
        text: t(smartMode ? 'palette.smartOff' : 'palette.smartOn'),
        icon: Sparkles,
        run: save({ smartMode: !smartMode }),
      },
      {
        id: 'clipboard',
        text: t(watchClipboard ? 'palette.clipboardOff' : 'palette.clipboardOn'),
        icon: ClipboardList,
        run: save({ watchClipboard: !watchClipboard }),
      },
    ]
    if (limitSpeed) {
      const run = save({ limitSpeed: false })
      entries.push({ id: 'unlimited', text: t('palette.unlimited'), icon: Gauge, run })
    }
    for (const n of [1, 5, 10]) {
      entries.push({
        id: `limit${n}`,
        text: t('palette.limit', { speed: speed(n * MB, false) }),
        icon: Gauge,
        run: save({ limitSpeed: true, speedLimit: n * MB }),
      })
    }
    const themes = [
      ['light', Sun],
      ['dark', Moon],
      ['system', SunMoon],
    ] as const
    for (const [name, icon] of themes) {
      if (name === theme) continue
      entries.push({ id: name, text: t(`palette.theme.${name}`), icon, run: save({ theme: name }) })
    }
    return entries
  })

  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean))
  const fits = (text: string) => words.every((word) => text.toLowerCase().includes(word))

  const found = $derived(commands.filter((c) => fits(c.text)))
  // Without a search, the commands are more useful than some eight downloads.
  const downloads = $derived.by((): Entry[] => {
    if (!words.length) return []
    const items = store.list.filter((item) => fits(item.info.name)).slice(0, 8)
    return items.map((item) => ({
      id: `download${item.id}`,
      text: item.info.name,
      icon: categoryIcon(item.category),
      run: () => {
        store.show('all')
        store.search = ''
        store.select(item.id)
        void store.openDetails(item.id)
      },
    }))
  })
  const all = $derived([...downloads, ...found])
  const at = $derived(Math.min(chosen, all.length - 1))

  function open(dialog: HTMLDialogElement) {
    dialog.showModal()
  }

  function run(entry: Entry | undefined) {
    if (!entry) return
    // First close this, because the command may open something else.
    onclose()
    entry.run()
  }

  function onkeydown(event: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key]
    if (step && all.length) chosen = (at + step + all.length) % all.length
    else if (event.key === 'Enter') run(all[at])
    else return
    event.preventDefault()
    document.getElementById(`entry-${all[at]?.id}`)?.scrollIntoView({ block: 'nearest' })
  }
</script>

{#snippet group(title: string, entries: Entry[])}
  {#if entries.length}
    <div role="group" aria-label={title}>
      <p class="px-3 pt-2.5 pb-1 text-xs font-medium text-muted">{title}</p>
      {#each entries as entry (entry.id)}
        {@const active = all[at]?.id === entry.id}
        <!-- The input has the keyboard. -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <div
          id="entry-{entry.id}"
          role="option"
          tabindex="-1"
          aria-selected={active}
          class="flex h-9 items-center gap-3 rounded-lg px-3 {active ? 'bg-press' : ''}"
          onclick={() => run(entry)}
          onpointermove={() => (chosen = all.findIndex((e) => e.id === entry.id))}
        >
          <entry.icon size={16} class="shrink-0 text-muted" aria-hidden />
          <span class="min-w-0 flex-1 truncate"><bdi>{entry.text}</bdi></span>
          {#if entry.keys}<kbd dir="ltr" class="font-sans text-xs text-muted">{entry.keys}</kbd>{/if}
        </div>
      {/each}
    </div>
  {/if}
{/snippet}

<dialog
  {@attach open}
  {onclose}
  onclick={(e) => e.target === e.currentTarget && e.currentTarget.close()}
  aria-label={t('action.palette')}
  class="mx-auto mt-[12vh] w-[36rem] max-w-[calc(100vw-2rem)] overflow-hidden rounded-2xl border border-line bg-raised shadow-float backdrop:bg-[oklch(0_0_0/0.25)] open:animate-[rise_120ms_ease-out]"
>
  <div class="flex items-center gap-3 border-b border-line px-4">
    <Search size={17} class="shrink-0 text-muted" aria-hidden />
    <!-- svelte-ignore a11y_autofocus -->
    <input
      autofocus
      role="combobox"
      aria-expanded="true"
      aria-controls="palette-results"
      aria-activedescendant={all[at] ? `entry-${all[at].id}` : undefined}
      aria-label={t('palette.placeholder')}
      placeholder={t('palette.placeholder')}
      class="h-12 w-full bg-transparent text-lg outline-none placeholder:text-muted"
      bind:value={query}
      oninput={() => (chosen = 0)}
      {onkeydown}
    />
  </div>
  <div
    id="palette-results"
    role="listbox"
    aria-label={t('action.palette')}
    class="max-h-[22rem] overflow-y-auto p-1.5"
  >
    {@render group(t('palette.downloads'), downloads)}
    {@render group(t('palette.commands'), found)}
    {#if !all.length}<p class="py-10 text-center text-muted">{t('palette.empty')}</p>{/if}
  </div>
</dialog>
