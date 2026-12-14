<script lang="ts">
  import Plus from '@lucide/svelte/icons/plus'
  import Trash from '@lucide/svelte/icons/trash-2'
  import { api } from '../lib/api'
  import { formatDate, number, t, weekDays } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Queue, QueueSettings, WhenDone } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Field from '../ui/Field.svelte'
  import IconButton from '../ui/IconButton.svelte'
  import Select from '../ui/Select.svelte'
  import Switch from '../ui/Switch.svelte'

  const MAIN = 1
  const EVERY_DAY = 0b111_1111
  /** At night, when nobody needs the connection. */
  const NIGHT = { start: 2 * 60, stop: 8 * 60, days: EVERY_DAY }

  const actions = $derived(
    (['nothing', 'close_app', 'sleep', 'hibernate', 'shut_down'] as WhenDone[])
      .filter((action) => action !== 'sleep' || store.app.canSleep)
      .filter((action) => action !== 'hibernate' || store.app.canHibernate)
      .map((action) => [action, t(`whenDone.${action}`)] as [WhenDone, string]),
  )

  function save({ id, running: _, ...settings }: Queue, change: Partial<QueueSettings>) {
    return store.run(() => api.changeQueue(id, { ...settings, ...change }))
  }

  function add() {
    const names = store.queues.map((queue) => queue.name)
    const base = t('settings.queue.new')
    let name = base
    for (let n = 2; names.includes(name); n++) name = `${base} ${number(n)}`
    const off = { start: null, stop: null, days: EVERY_DAY }
    return store.run(() => api.addQueue({ name, maxActive: 3, whenDone: 'nothing', ...off }))
  }

  const scheduled = (queue: Queue) => queue.start !== null || queue.stop !== null

  const asText = (minutes: number | null) =>
    minutes === null
      ? ''
      : [Math.floor(minutes / 60), minutes % 60].map((n) => String(n).padStart(2, '0')).join(':')

  function asMinutes(text: string): number | null {
    const [hours, minutes] = text.split(':').map(Number)
    return text ? hours! * 60 + minutes! : null
  }

  /** 1 January 2024 was a Monday. */
  const dayName = (day: number, weekday: 'short' | 'long') =>
    formatDate(Date.UTC(2024, 0, 1 + day), { weekday, timeZone: 'UTC' })
</script>

{#snippet time(queue: Queue, which: 'start' | 'stop')}
  <Field label={t(`settings.queue.${which}`)} inline>
    {#snippet children(id)}
      <input
        {id}
        type="time"
        dir="ltr"
        class="field w-32!"
        value={asText(queue[which])}
        onchange={async (e) => {
          const field = e.currentTarget
          const saved = await save(queue, { [which]: asMinutes(field.value) })
          if (!saved) field.value = asText(queue[which])
        }}
      />
    {/snippet}
  </Field>
{/snippet}

{#each store.queues as queue (queue.id)}
  {@const name = store.queueName(queue)}
  <section aria-label={name} class="space-y-3 rounded-xl border border-line p-3.5">
    <div class="flex items-center gap-2">
      <input
        class="field font-medium"
        dir="auto"
        aria-label={t('settings.queue.name')}
        placeholder={t('queue.main')}
        value={queue.name}
        onchange={async (e) => {
          const field = e.currentTarget
          if (!(await save(queue, { name: field.value }))) field.value = queue.name
        }}
      />
      {#if queue.id !== MAIN}
        <IconButton
          icon={Trash}
          label={t('settings.queue.remove', { name })}
          onclick={() => store.run(() => api.removeQueue(queue.id))}
        />
      {/if}
    </div>
    <Field label={t('settings.queue.active')} inline>
      {#snippet children(id)}
        <Select
          {id}
          class="w-32"
          value={String(queue.maxActive)}
          options={[...new Set([1, 2, 3, 4, 5, 6, 8, 10, 20, 50, queue.maxActive])]
            .sort((a, b) => a - b)
            .map((n) => [String(n), number(n)])}
          onchange={(n) => save(queue, { maxActive: Number(n) })}
        />
      {/snippet}
    </Field>
    <Switch
      label={t('settings.queue.schedule')}
      hint={t('settings.queue.schedule.hint')}
      checked={scheduled(queue)}
      onchange={(on) => save(queue, on ? NIGHT : { start: null, stop: null })}
    />
    {#if scheduled(queue)}
      {@render time(queue, 'start')}
      {@render time(queue, 'stop')}
      <p class="-mt-1.5 text-sm text-muted">{t('settings.queue.stop.hint')}</p>
      <div
        role="group"
        aria-label={t('settings.queue.days')}
        class="flex items-center justify-between gap-1"
      >
        {#each weekDays() as day (day)}
          {@const on = (queue.days & (1 << day)) !== 0}
          <button
            type="button"
            aria-pressed={on}
            aria-label={dayName(day, 'long')}
            class="h-8 min-w-0 flex-1 truncate rounded-lg border px-1 text-xs transition-colors {on
              ? 'border-transparent bg-accent-soft font-medium text-accent'
              : 'border-line-strong text-muted hover:bg-hover'}"
            onclick={() => {
              const days = queue.days ^ (1 << day)
              // A schedule without any day is none.
              if (days) void save(queue, { days })
            }}
          >
            {dayName(day, 'short')}
          </button>
        {/each}
      </div>
    {/if}
    <Field
      label={t('settings.queue.whenDone')}
      hint={queue.whenDone !== 'nothing' && !scheduled(queue) ? t('settings.queue.once') : undefined}
      inline
    >
      {#snippet children(id)}
        <Select
          {id}
          class="w-44"
          value={queue.whenDone}
          options={actions}
          onchange={(whenDone) => save(queue, { whenDone })}
        />
      {/snippet}
    </Field>
  </section>
{/each}
<Button onclick={add}><Plus size={15} aria-hidden />{t('settings.queue.add')}</Button>
