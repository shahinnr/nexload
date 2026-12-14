<script lang="ts">
  import { duration, formatDate, size, speed, t } from '../lib/i18n.svelte'
  import { ticks, type Bucket, type Span } from '../lib/statistics'

  interface Props {
    title: string
    buckets: Bucket[]
    span: Span
  }
  let { title, buckets, span }: Props = $props()

  /** The bar that the mouse or the keyboard is on. */
  let chosen = $state<number | null>(null)
  let width = $state(0)

  const lines = $derived(ticks(Math.max(...buckets.map((b) => b.bytes))))
  const top = $derived(lines.at(-1) || 1)
  const at = $derived(chosen === null ? undefined : buckets[chosen])

  /** Every bar has its name in the tooltip and in the table; below it only where it fits. */
  const every = $derived(Math.max(1, Math.ceil((buckets.length * 46) / Math.max(width, 1))))

  const short = (start: number) =>
    formatDate(start, {
      timeZone: 'UTC',
      ...(span === 'month' ? { month: 'short' } : { month: 'numeric', day: 'numeric' }),
    })

  function long(start: number): string {
    if (span === 'month') {
      return formatDate(start, { timeZone: 'UTC', month: 'long', year: 'numeric' })
    }
    const day = formatDate(start, { timeZone: 'UTC', dateStyle: 'medium' })
    return span === 'week' ? t('statistics.weekOf', { date: day }) : day
  }

  const average = (b: Bucket) => speed(b.seconds ? b.bytes / b.seconds : 0)

  function onkeydown(event: KeyboardEvent) {
    const last = buckets.length - 1
    const now = chosen ?? last
    const to = { ArrowLeft: now - 1, ArrowRight: now + 1, Home: 0, End: last }[event.key]
    if (to === undefined) return
    event.preventDefault()
    chosen = Math.max(0, Math.min(to, last))
  }
</script>

<section>
  <h2 class="mb-4 font-medium">{title}</h2>
  <!-- Time runs from left to right in every language, like in the other charts. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div
    dir="ltr"
    role="group"
    aria-label={title}
    tabindex="0"
    class="relative flex gap-2 rounded-lg"
    {onkeydown}
    onfocus={(e) => {
      if (e.currentTarget.matches(':focus-visible')) chosen = buckets.length - 1
    }}
    onblur={() => (chosen = null)}
    onpointerleave={() => (chosen = null)}
  >
    <div class="relative h-44 w-20 shrink-0 text-xs text-muted" aria-hidden="true">
      {#each lines as line (line)}
        <span
          dir="auto"
          class="absolute end-0 translate-y-1/2 whitespace-nowrap tabular-nums"
          style:bottom="{(line / top) * 100}%"
        >
          {size(line, false)}
        </span>
      {/each}
    </div>
    <div class="min-w-0 flex-1" bind:clientWidth={width}>
      <div class="relative h-44">
        {#each lines as line (line)}
          <div class="absolute inset-x-0 h-px bg-line" style:bottom="{(line / top) * 100}%"></div>
        {/each}
        <div class="absolute inset-0 flex">
          {#each buckets as bucket, i (bucket.start)}
            <!-- The whole height reacts, because a short bar is hard to hit. -->
            <div
              role="presentation"
              class="flex h-full min-w-0 flex-1 items-end justify-center px-px {chosen === i
                ? 'bg-hover'
                : ''}"
              onpointerenter={() => (chosen = i)}
            >
              <div
                class="w-full max-w-6 rounded-t bg-accent"
                style:height="{(bucket.bytes / top) * 100}%"
                style:min-height={bucket.bytes ? '2px' : null}
              ></div>
            </div>
          {/each}
        </div>
      </div>
      <div class="flex pt-1.5 text-xs text-muted" aria-hidden="true">
        {#each buckets as bucket, i (bucket.start)}
          <span class="flex w-0 flex-1 justify-center whitespace-nowrap tabular-nums">
            {(buckets.length - 1 - i) % every === 0 ? short(bucket.start) : ''}
          </span>
        {/each}
      </div>
    </div>
    <div role="status" class="contents">
      {#if at && chosen !== null}
        {@const share = (chosen + 0.5) / buckets.length}
        <div
          dir="auto"
          class="pointer-events-none absolute -top-3 z-10 rounded-lg border border-line bg-raised px-3 py-2 text-sm shadow-float"
          style:left="calc(5.5rem + (100% - 5.5rem) * {share})"
          style:transform="translateX({share > 0.5 ? 'calc(-100% - 1rem)' : '1rem'})"
        >
          <p class="font-semibold whitespace-nowrap">{size(at.bytes)}</p>
          <p class="whitespace-nowrap text-muted">{long(at.start)}</p>
          {#if at.seconds}
            <p class="whitespace-nowrap text-muted">{t('detail.average')}: {average(at)}</p>
          {/if}
        </div>
      {/if}
    </div>
  </div>
  <details class="mt-3">
    <summary class="w-fit rounded text-sm text-accent">{t('statistics.table')}</summary>
    <table class="mt-2 w-full text-sm tabular-nums">
      <thead class="text-muted">
        <tr class="border-b border-line">
          {#each ['date', 'volume', 'average', 'peak', 'saved'] as const as column (column)}
            <th scope="col" class="py-1.5 pe-3 text-start font-medium">
              {t(`statistics.${column}`)}
            </th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each buckets.filter((b) => b.bytes).reverse() as bucket (bucket.start)}
          <tr class="border-b border-line">
            <th scope="row" class="py-1.5 pe-3 text-start font-normal">{long(bucket.start)}</th>
            <td class="pe-3">{size(bucket.bytes)}</td>
            <td class="pe-3">{average(bucket)}</td>
            <td class="pe-3">{speed(bucket.peak)}</td>
            <td>{duration(bucket.saved)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </details>
</section>
