<script lang="ts">
  import ChartColumn from '@lucide/svelte/icons/chart-column'
  import { api } from '../lib/api'
  import { duration, locale, size, speed, t, weekDays } from '../lib/i18n.svelte'
  import { asDay, fill, starts, today, type Span } from '../lib/statistics'
  import { store } from '../lib/store.svelte'
  import type { Statistics } from '../lib/types'
  import Select from '../ui/Select.svelte'
  import ShareList from './ShareList.svelte'
  import VolumeChart from './VolumeChart.svelte'

  /** The numbers of a running download arrive in the database with some delay anyway. */
  const REFRESH = 10_000

  let span = $state<Span>('day')
  let found = $state.raw<{ statistics: Statistics; span: Span; starts: number[] } | null>(null)

  $effect(() => {
    const wanted = span
    let current = true
    async function load() {
      const days = starts(wanted, today(), locale(), weekDays()[0]!)
      const statistics = await api.statistics(asDay(days[0]!))
      // The old numbers stay until the new ones are here.
      if (current) found = { statistics, span: wanted, starts: days }
    }
    void store.run(load)
    const timer = setInterval(() => load().catch(console.error), REFRESH)
    return () => {
      current = false
      clearInterval(timer)
    }
  })

  const buckets = $derived(found ? fill(found.starts, found.statistics.days) : [])
  const bytes = $derived(buckets.reduce((sum, b) => sum + b.bytes, 0))
  const seconds = $derived(buckets.reduce((sum, b) => sum + b.seconds, 0))
  const titles = { day: 'statistics.perDay', week: 'statistics.perWeek', month: 'statistics.perMonth' } as const

  const tiles = $derived([
    [t('statistics.volume'), size(bytes)],
    [t('statistics.average'), speed(seconds ? bytes / seconds : 0)],
    [t('statistics.peak'), speed(buckets.reduce((most, b) => Math.max(most, b.peak), 0))],
    [t('statistics.saved'), duration(buckets.reduce((sum, b) => sum + b.saved, 0))],
  ] as const)
</script>

<main class="@container flex min-w-0 flex-1 flex-col">
  <div class="flex items-center gap-3 px-5 pt-4 pb-3">
    <h1 class="flex-1 truncate text-xl font-semibold">{t('nav.statistics')}</h1>
    <Select
      aria-label={t('statistics.period')}
      class="w-44"
      value={span}
      options={[
        ['day', t('statistics.day')],
        ['week', t('statistics.week')],
        ['month', t('statistics.month')],
      ]}
      onchange={(chosen) => (span = chosen)}
    />
  </div>
  {#if found && bytes > 0}
    <div class="min-h-0 flex-1 space-y-7 overflow-y-auto px-5 pt-1 pb-6">
      <div>
        <dl class="grid grid-cols-2 gap-x-4 gap-y-5 @2xl:grid-cols-4">
          {#each tiles as [label, value] (label)}
            <div>
              <dt class="text-sm text-muted">{label}</dt>
              <dd class="text-xl font-semibold">{value}</dd>
            </div>
          {/each}
        </dl>
        <p class="mt-2.5 text-xs text-muted">
          {t('statistics.saved')}: {t('statistics.saved.hint')}
        </p>
      </div>
      <VolumeChart {buckets} span={found.span} title={t(titles[found.span])} />
      <div class="grid gap-x-10 gap-y-7 @2xl:grid-cols-2">
        {#if found.statistics.interfaces.length}
          <ShareList title={t('statistics.interfaces')} entries={found.statistics.interfaces} />
        {/if}
        <ShareList title={t('statistics.hosts')} entries={found.statistics.hosts} whole={bytes} />
      </div>
    </div>
  {:else if found}
    <div class="flex flex-1 flex-col items-center justify-center gap-1 p-8 text-center">
      <ChartColumn size={32} strokeWidth={1.4} class="mb-3 text-muted" aria-hidden />
      <p class="text-lg font-semibold">{t('statistics.empty.title')}</p>
      <p class="text-muted">{t('statistics.empty.text')}</p>
    </div>
  {/if}
</main>
