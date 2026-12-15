<script lang="ts">
  import ExternalLink from '@lucide/svelte/icons/external-link'
  import Folder from '@lucide/svelte/icons/folder-open'
  import Pause from '@lucide/svelte/icons/pause'
  import Play from '@lucide/svelte/icons/play'
  import Plus from '@lucide/svelte/icons/plus'
  import X from '@lucide/svelte/icons/x'
  import { api } from '../lib/api'
  import { clock, dateTime, has, number, percent, size, speed, t } from '../lib/i18n.svelte'
  import { store, type Item } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Field from '../ui/Field.svelte'
  import IconButton from '../ui/IconButton.svelte'
  import Progress from '../ui/Progress.svelte'
  import Select from '../ui/Select.svelte'
  import Switch from '../ui/Switch.svelte'
  import FailureNote from './FailureNote.svelte'
  import QueueSelect from './QueueSelect.svelte'
  import SegmentMap from './SegmentMap.svelte'
  import SpeedGraph from './SpeedGraph.svelte'
  import { amount, status, tone } from './status'

  let { item }: { item: Item } = $props()

  const info = $derived(item.info)
  const details = $derived(store.details)
  const complete = $derived(info.state === 'completed')
  const MB = 1 << 20

  let mirror = $state<string | null>(null)

  async function saveMirror() {
    const url = mirror?.trim()
    if (!url || (await store.run(() => api.addMirror(info.id, url)))) {
      mirror = null
      await store.openDetails(info.id)
    }
  }

  async function saveChecksum(text: string) {
    await store.run(() => api.setChecksum(info.id, text.trim() || null))
    await store.openDetails(info.id)
  }

  const connectionOptions = $derived([
    ['0', t('detail.automatic')] as [string, string],
    ...[1, 2, 4, 8, 12, 16, 24, 32].map((n) => [String(n), number(n)] as [string, string]),
  ])
</script>

{#snippet heading(text: string)}
  <h3 class="mb-2 text-xs font-medium text-muted">{text}</h3>
{/snippet}

<aside
  aria-label={t('action.details')}
  class="flex w-[22rem] shrink-0 flex-col border-s border-line max-lg:w-80"
>
  <header class="flex items-start gap-2 px-4 pt-3.5 pb-2">
    <h2 dir="auto" class="text-side selectable line-clamp-3 min-w-0 flex-1 pt-1 font-semibold break-words">
      {info.name}
    </h2>
    <IconButton icon={X} label={t('action.close')} onclick={() => store.closeDetails()} />
  </header>

  <div class="min-h-0 flex-1 space-y-6 overflow-y-auto px-4 pt-1 pb-5">
    <section class="space-y-2.5">
      <Progress
        value={item.active && item.total === null ? null : (item.fraction ?? (complete ? 1 : 0))}
        tone={tone(item)}
        label={info.name}
      />
      <div class="flex justify-between gap-3 text-sm tabular-nums">
        <span>{amount(item)}</span>
        {#if item.fraction !== null && !complete}<span>{percent(item.fraction)}</span>{/if}
      </div>
      {#if !item.active}<p class="text-sm text-muted">{status(item)}</p>{/if}
      <div class="flex flex-wrap gap-2">
        {#if complete}
          <Button kind="primary" onclick={() => store.run(() => api.openFile(info.id))}>
            <ExternalLink size={15} aria-hidden />{t('action.open')}
          </Button>
        {:else if item.busy}
          {#if info.state === 'waiting'}
            <Button kind="primary" onclick={() => store.run(() => api.startNow([info.id]))}>
              <Play size={15} aria-hidden />{t('action.startNow')}
            </Button>
          {/if}
          <Button onclick={() => store.run(() => api.pause([info.id]))}>
            <Pause size={15} aria-hidden />{t('action.pause')}
          </Button>
        {:else if !info.error}
          <Button kind="primary" onclick={() => store.run(() => api.start([info.id]))}>
            <Play size={15} aria-hidden />{t(info.state === 'queued' ? 'action.start' : 'action.resume')}
          </Button>
        {/if}
        <Button onclick={() => store.run(() => api.openFolder(info.id))}>
          <Folder size={15} aria-hidden />{t('action.openFolder')}
        </Button>
      </div>
    </section>

    {#if info.error}
      <FailureNote failure={info.error} mild={info.state === 'paused'}>
        {#if info.planned && ['link_expired', 'media_unavailable', 'login_needed'].includes(info.error.kind)}
          <Button onclick={() => store.run(() => api.openPage(info.id))}>
            {t('refresh.open')}
          </Button>
        {:else if info.error.kind === 'link_expired'}
          <Button onclick={() => (store.panel = { name: 'refresh', id: info.id })}>
            {t('action.refresh')}
          </Button>
        {:else if info.error.kind === 'remote_changed' || info.error.kind === 'checksum_mismatch'}
          <Button onclick={() => (store.panel = { name: 'restart', id: info.id })}>
            {t('action.restart')}
          </Button>
        {:else}
          <Button onclick={() => store.run(() => api.start([info.id]))}>{t('action.retry')}</Button>
        {/if}
        {#if info.error.kind.startsWith('component_')}
          <Button onclick={() => (store.panel = { name: 'settings', page: 'media' })}>
            {t('action.settings')}
          </Button>
        {/if}
        {#if ['data_cap_reached', 'metered_connection', 'proxy'].includes(info.error.kind)}
          <Button onclick={() => (store.panel = { name: 'settings', page: 'network' })}>
            {t('action.settings')}
          </Button>
        {/if}
      </FailureNote>
    {/if}

    {#if info.outcome.problem}<FailureNote failure={info.outcome.problem} mild />{/if}

    {#if details}
      {#if item.active || details.speeds.length}
        <section>
          {#if item.active}
            <div class="mb-2 flex items-baseline justify-between gap-3">
              <p class="text-xl font-semibold tabular-nums">{speed(item.speed)}</p>
              <p class="truncate text-sm text-muted tabular-nums">{status(item)}</p>
            </div>
          {/if}
          <SpeedGraph speeds={details.speeds} />
        </section>
      {/if}

      {#if complete || (details.segments.length && item.total)}
        <section>
          <div class="flex items-baseline justify-between">
            {@render heading(t('detail.parts'))}
            {#if item.active}
              <p class="text-xs text-muted tabular-nums">
                {t('detail.connections')}: {number(item.connections)}
              </p>
            {/if}
          </div>
          <SegmentMap
            segments={details.segments}
            total={item.total}
            fraction={item.fraction ?? 0}
            connections={item.connections}
            {complete}
          />
          {#if details.playable && !complete && ['video', 'music'].includes(item.category)}
            <div class="mt-2.5 flex items-center justify-between gap-3">
              <p class="text-sm text-good">{t('detail.playable')}</p>
              <Button onclick={() => store.run(() => api.play(info.id))}>
                <Play size={15} aria-hidden />{t('action.play')}
              </Button>
            </div>
          {/if}
        </section>
      {/if}

      {#if details.interfaces.length > 1}
        <section>
          {@render heading(t('detail.interfaces'))}
          <ul class="space-y-1.5 text-sm tabular-nums">
            {#each details.interfaces as share (share.name)}
              <li class="flex justify-between gap-3">
                <span dir="auto" class="truncate">{share.name}</span>
                <span class="text-muted">{size(share.received)} · {number(share.connections)}</span>
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if !complete}
        <section class="space-y-3">
          {@render heading(t('detail.options'))}
          {#if store.queues.length > 1}
            <Field label={t('add.queue')} inline>
              {#snippet children(id)}
                <div class="w-32 shrink-0">
                  <QueueSelect
                    {id}
                    value={info.queue}
                    onchange={(queue) => store.run(() => api.setQueue([info.id], queue))}
                  />
                </div>
              {/snippet}
            </Field>
          {/if}
          {#if !info.planned}
            <Field label={t('detail.connections')} inline>
              {#snippet children(id)}
                <Select
                  {id}
                  class="w-32"
                  value={String(info.connections ?? 0)}
                  options={connectionOptions}
                  onchange={(n) => store.run(() => api.setConnections(info.id, Number(n) || null))}
                />
              {/snippet}
            </Field>
          {/if}
          <Field label="{t('detail.limit')} ({t('unit.megabytesPerSecond')})" inline>
            {#snippet children(id)}
              <span class="w-32 shrink-0">
                <input
                  {id}
                  dir="ltr"
                  type="number"
                  min="0"
                  step="0.1"
                  class="field"
                  placeholder={t('tray.unlimited')}
                  value={info.speedLimit ? +(info.speedLimit / MB).toFixed(2) : ''}
                  onchange={(e) => {
                    const limit = Math.round(Number(e.currentTarget.value) * MB)
                    void store.run(() => api.setSpeedLimit(info.id, limit > 0 ? limit : null))
                  }}
                />
              </span>
            {/snippet}
          </Field>
          {#if !info.planned}
            <Switch
              label={t('add.sequential')}
              checked={info.sequential}
              onchange={(on) => store.run(() => api.setSequential(info.id, on))}
            />
          {/if}
        </section>
      {/if}

      <section class="space-y-3 text-sm">
        <div>
          {@render heading(t('detail.source'))}
          {#each [info.url, ...details.mirrors] as url (url)}
            <p dir="ltr" class="selectable line-clamp-2 text-start break-all">{url}</p>
          {/each}
          {#if mirror !== null}
            <div class="mt-2 flex gap-2">
              <!-- svelte-ignore a11y_autofocus -->
              <input
                autofocus
                dir="ltr"
                class="field"
                aria-label={t('detail.mirror.add')}
                placeholder={t('add.url.placeholder')}
                bind:value={mirror}
                onkeydown={(e) => {
                  if (e.key === 'Enter') void saveMirror()
                  if (e.key === 'Escape') mirror = null
                }}
              />
              <Button onclick={saveMirror}>{t('action.apply')}</Button>
            </div>
          {:else if !complete && !info.planned}
            <button
              type="button"
              class="mt-1 flex items-center gap-1 rounded text-accent hover:underline"
              onclick={() => (mirror = '')}
            >
              <Plus size={14} aria-hidden />{t('detail.mirror.add')}
            </button>
          {/if}
        </div>
        <div>
          {@render heading(t('add.checksum'))}
          {#if complete}
            <p dir="ltr" class="selectable text-start break-all">{details.checksum ?? '–'}</p>
          {:else}
            <input
              dir="ltr"
              class="field"
              aria-label={t('add.checksum')}
              value={details.checksum ?? ''}
              onchange={(e) => saveChecksum(e.currentTarget.value)}
            />
          {/if}
        </div>
        <div>
          {@render heading(t('detail.folder'))}
          <p dir="ltr" class="selectable text-start break-all">
            {info.outcome.extracted ?? info.directory}
          </p>
        </div>
        <div class="flex gap-8">
          <div>
            {@render heading(t('detail.added'))}
            <p>{dateTime(info.createdAt * 1000)}</p>
          </div>
          {#if info.completedAt}
            <div>
              {@render heading(t('detail.completed'))}
              <p>{dateTime(info.completedAt * 1000)}</p>
            </div>
          {/if}
        </div>
      </section>

      <section>
        {@render heading(t('detail.log'))}
        {#if details.log.length}
          <ol class="space-y-1.5 text-xs">
            {#each details.log.toReversed() as entry, i (details.log.length - i)}
              {@const key = `log.${entry.what}`}
              <li class="flex gap-2.5">
                <time class="shrink-0 text-muted tabular-nums">{clock(entry.time)}</time>
                <span class="min-w-0 break-words">
                  {has(key) ? t(key, { subject: entry.subject ?? '' }) : entry.what}
                  {#if entry.error}
                    <span class="text-muted" title={entry.error.message}>
                      · {store.explain(entry.error)}
                    </span>
                  {/if}
                </span>
              </li>
            {/each}
          </ol>
        {:else}
          <p class="text-xs text-muted">{t('detail.log.empty')}</p>
        {/if}
      </section>
    {/if}
  </div>
</aside>
