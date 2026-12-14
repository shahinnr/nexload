<script lang="ts">
  import { automaticFolder } from '../lib/addform.svelte'
  import { api, asFailure } from '../lib/api'
  import { plural, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Existing, Failure } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'
  import Field from '../ui/Field.svelte'
  import Select from '../ui/Select.svelte'
  import CategorySelect from './CategorySelect.svelte'
  import FailureNote from './FailureNote.svelte'
  import FolderField from './FolderField.svelte'
  import QueueSelect from './QueueSelect.svelte'

  let { text: first, onclose }: { text: string; onclose: () => void } = $props()

  /** Links that the preview shows. */
  const PREVIEW = 100

  // svelte-ignore state_referenced_locally
  let text = $state(first)
  let links = $state.raw<string[]>([])
  let failure = $state.raw<Failure | null>(null)
  let directory = $state('')
  let category = $state('')
  let queue = $state(store.queues[0]!.id)
  let existing = $state<Existing>('skip')
  let busy = $state(false)

  const folder = $derived(
    directory || (category ? automaticFolder(category) : store.settings.downloadFolder),
  )

  // The program itself finds the links, so that this list is what will be downloaded.
  $effect(() => {
    const asked = text
    let current = true
    const timer = setTimeout(async () => {
      try {
        const found = asked.trim() ? await api.parseLinks(asked) : []
        if (current) [links, failure] = [found, null]
      } catch (error) {
        if (current) [links, failure] = [[], asFailure(error)]
      }
    }, 200)
    return () => {
      current = false
      clearTimeout(timer)
    }
  })

  async function open() {
    const content = await api.pickLinkFile()
    if (content !== null) text = content
  }

  async function browse() {
    directory = (await api.pickFolder(folder)) ?? directory
  }

  async function submit(start: boolean) {
    if (!links.length || busy) return
    busy = true
    const place = { directory: directory || null, category: category || null, fileName: null }
    try {
      const { added, skipped } = await api.addBatch({ ...place, links, queue, existing, start })
      store.toast({
        kind: 'good',
        text: t('batch.added', { count: added }),
        detail: skipped ? t('batch.skipped', { count: skipped }) : undefined,
      })
      onclose()
    } catch (error) {
      failure = asFailure(error)
    } finally {
      busy = false
    }
  }
</script>

<Dialog title={t('batch.title')} {onclose} size="w-[38rem]" onsubmit={() => submit(true)}>
  <div class="space-y-4">
    <Field label={t('batch.links')} hint={t('batch.hint')}>
      {#snippet children(id)}
        <!-- svelte-ignore a11y_autofocus -->
        <textarea
          {id}
          autofocus
          dir="ltr"
          rows="5"
          class="field whitespace-pre"
          spellcheck="false"
          placeholder={t('add.url.placeholder')}
          bind:value={text}
        ></textarea>
      {/snippet}
    </Field>
    <div class="flex items-center justify-between gap-3">
      <Button onclick={() => store.run(open)}>{t('batch.file')}</Button>
      <p role="status" class="text-muted">{plural('batch.count', links.length)}</p>
    </div>
    {#if failure}<FailureNote {failure} />{/if}
    {#if links.length}
      <ol class="max-h-32 overflow-y-auto rounded-xl border border-line py-1.5 text-sm" dir="ltr">
        {#each links.slice(0, PREVIEW) as link, i (i)}
          <li class="selectable truncate px-3 py-0.5" title={link}>{link}</li>
        {/each}
        {#if links.length > PREVIEW}
          <li dir="auto" class="px-3 py-0.5 text-muted">
            {t('batch.more', { count: links.length - PREVIEW })}
          </li>
        {/if}
      </ol>
    {/if}
    <Field label={t('add.folder')}>
      {#snippet children(id)}
        <FolderField
          {id}
          value={directory}
          placeholder={folder}
          onbrowse={browse}
          onchange={(chosen) => (directory = chosen)}
        />
      {/snippet}
    </Field>
    <div class="grid grid-cols-2 gap-4">
      <Field label={t('add.category')}>
        {#snippet children(id)}
          <CategorySelect {id} value={category} onchange={(chosen) => (category = chosen)} />
        {/snippet}
      </Field>
      <Field label={t('add.queue')}>
        {#snippet children(id)}
          <QueueSelect {id} value={queue} onchange={(chosen) => (queue = chosen)} />
        {/snippet}
      </Field>
    </div>
    <Field label={t('batch.existing')} inline>
      {#snippet children(id)}
        <Select
          {id}
          class="w-44"
          value={existing}
          options={[
            ['skip', t('duplicate.skip')],
            ['rename', t('duplicate.rename')],
            ['overwrite', t('duplicate.overwrite')],
          ]}
          onchange={(choice) => (existing = choice)}
        />
      {/snippet}
    </Field>
  </div>
  {#snippet footer()}
    <Button disabled={!links.length || busy} onclick={() => submit(false)}>{t('add.later')}</Button>
    <Button kind="primary" disabled={!links.length || busy} onclick={() => submit(true)}>
      {t('add.start')}
    </Button>
  {/snippet}
</Dialog>
