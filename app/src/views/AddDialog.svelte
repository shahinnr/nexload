<script lang="ts">
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import { AddForm } from '../lib/addform.svelte'
  import { size, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'
  import Field from '../ui/Field.svelte'
  import Switch from '../ui/Switch.svelte'
  import AfterOptions from './AfterOptions.svelte'
  import ArchiveList from './ArchiveList.svelte'
  import CategorySelect from './CategorySelect.svelte'
  import DuplicateQuestion from './DuplicateQuestion.svelte'
  import FailureNote from './FailureNote.svelte'
  import FolderField from './FolderField.svelte'
  import PageNote from './PageNote.svelte'
  import { categoryIcon } from './icons'
  import QueueSelect from './QueueSelect.svelte'

  let { url, onclose }: { url: string; onclose: () => void } = $props()

  // svelte-ignore state_referenced_locally
  const form = new AddForm(url)
  const ready = $derived(form.valid && !form.busy && (!form.entries || form.chosen.size > 0))

  async function submit(start: boolean) {
    if (ready && !form.duplicate && (await form.submit(start))) onclose()
  }

  const addMany = (text: string) => (store.panel = { name: 'batch', text })

  function onpaste(event: ClipboardEvent) {
    const text = event.clipboardData?.getData('text') ?? ''
    if ((text.match(/https?:\/\//gi)?.length ?? 0) < 2) return
    event.preventDefault()
    addMany(text)
  }
</script>

<Dialog title={t('add.title')} {onclose} size="w-[34rem]" onsubmit={() => submit(true)}>
  <!-- The question was about what the form said before. -->
  <div class="space-y-4" oninput={() => (form.duplicate = null)}>
    <Field label={t('add.url')}>
      {#snippet children(id)}
        <!-- svelte-ignore a11y_autofocus -->
        <input
          {id}
          autofocus
          dir="ltr"
          class="field"
          spellcheck="false"
          placeholder={t('add.url.placeholder')}
          value={form.url}
          oninput={(e) => form.setUrl(e.currentTarget.value)}
          {onpaste}
        />
      {/snippet}
    </Field>

    {#if /\[\w+-\w+\]/.test(form.url)}
      <div class="flex items-center justify-between gap-3">
        <p>{t('add.pattern')}</p>
        <Button onclick={() => addMany(form.url)}>{t('action.addMany')}</Button>
      </div>
    {:else if form.checking}
      <p role="status" class="flex h-12 items-center gap-2.5 text-muted">
        <LoaderCircle size={16} class="animate-spin" aria-hidden />{t('add.checking')}
      </p>
    {:else if form.failure}
      <FailureNote failure={form.failure} />
    {:else if form.file?.page}
      <PageNote url={form.url} onopened={onclose} />
    {:else if form.file}
      {@const Icon = categoryIcon(form.category || form.fitting)}
      <div role="status" class="flex items-center gap-3 rounded-xl bg-hover p-3">
        <span
          class="flex size-9 shrink-0 items-center justify-center rounded-[10px] bg-press text-muted"
        >
          <Icon size={18} aria-hidden />
        </span>
        <div class="min-w-0">
          <p dir="auto" class="text-side truncate font-medium">{form.fileName}</p>
          <p class="text-sm text-muted">
            {form.file.total === null ? t('status.unknownSize') : size(form.file.total)}
            {#if form.file.resumable}· {t('add.resumable')}{/if}
          </p>
        </div>
      </div>
      {#if !form.file.resumable}<p class="text-sm text-warn">{t('add.notResumable')}</p>{/if}
      {#if form.entries}
        <ArchiveList {form} />
        <Button kind="quiet" onclick={() => (form.entries = null)}>{t('add.archive.whole')}</Button>
      {:else if form.file.archive}
        <Button disabled={form.loadingEntries} onclick={() => form.listArchive()}>
          {#if form.loadingEntries}
            <LoaderCircle size={15} class="animate-spin" aria-hidden />
          {/if}
          {t(form.loadingEntries ? 'add.archive.loading' : 'add.archive')}
        </Button>
      {/if}
    {/if}

    <Field label={t('add.folder')}>
      {#snippet children(id)}
        <FolderField
          {id}
          value={form.directory}
          placeholder={form.folder}
          onbrowse={() => form.browse()}
          onchange={(folder) => (form.directory = folder)}
        />
      {/snippet}
    </Field>
    <div class="grid grid-cols-2 gap-4">
      <Field label={t('add.category')}>
        {#snippet children(id)}
          <CategorySelect
            {id}
            value={form.category}
            fitting={form.fileName && form.fitting}
            onchange={(category) => (form.category = category)}
          />
        {/snippet}
      </Field>
      <Field label={t('add.queue')}>
        {#snippet children(id)}
          <QueueSelect {id} value={form.queue} onchange={(queue) => (form.queue = queue)} />
        {/snippet}
      </Field>
    </div>

    <details class="group/more">
      <summary class="w-fit rounded text-sm text-accent">{t('add.more')}</summary>
      <div class="space-y-4 pt-3">
        {#if !form.entries}
          <Field label={t('add.name')}>
            {#snippet children(id)}
              <input
                {id}
                dir="auto"
                class="field"
                placeholder={form.file?.name}
                bind:value={form.name}
              />
            {/snippet}
          </Field>
          <Field label={t('add.checksum')} hint={t('add.checksum.hint')}>
            {#snippet children(id)}
              <input {id} dir="ltr" class="field" spellcheck="false" bind:value={form.checksum} />
            {/snippet}
          </Field>
        {/if}
        <Field label={t('add.mirrors')} hint={t('add.mirrors.hint')}>
          {#snippet children(id)}
            <textarea {id} dir="ltr" rows="2" class="field" spellcheck="false" bind:value={form.mirrors}
            ></textarea>
          {/snippet}
        </Field>
        <Switch
          label={t('add.sequential')}
          hint={t('add.sequential.hint')}
          checked={form.sequential}
          onchange={(on) => (form.sequential = on)}
        />
        <h3 class="pt-1 text-sm font-medium text-muted">{t('add.after')}</h3>
        <AfterOptions
          single
          value={form.after ?? store.settings.after}
          onchange={(after) => (form.after = after)}
        />
      </div>
    </details>
  </div>

  {#snippet footer()}
    {#if form.duplicate}
      <DuplicateQuestion {form} ondone={onclose} />
    {:else}
      <Button kind="quiet" class="me-auto -ms-3" onclick={() => addMany('')}>
        {t('action.addMany')}
      </Button>
      <Button disabled={!ready} onclick={() => submit(false)}>{t('add.later')}</Button>
      <Button kind="primary" disabled={!ready} onclick={() => submit(true)}>
        {t('add.start')}
      </Button>
    {/if}
  {/snippet}
</Dialog>
