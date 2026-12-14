<script lang="ts">
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import { AddForm } from '../lib/addform.svelte'
  import { fileType } from '../lib/files'
  import { size, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'
  import Field from '../ui/Field.svelte'
  import Switch from '../ui/Switch.svelte'
  import ArchiveList from './ArchiveList.svelte'
  import FailureNote from './FailureNote.svelte'
  import FolderField from './FolderField.svelte'
  import { typeIcons } from './icons'

  let { url, onclose }: { url: string; onclose: () => void } = $props()

  // svelte-ignore state_referenced_locally
  const form = new AddForm(store.settings.downloadFolder, url)
  const ready = $derived(form.valid && !form.busy && (!form.entries || form.chosen.size > 0))

  async function submit(start: boolean) {
    if (ready && (await form.submit(start))) onclose()
  }
</script>

<Dialog title={t('add.title')} {onclose} size="w-[34rem]" onsubmit={() => submit(true)}>
  <div class="space-y-4">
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
        />
      {/snippet}
    </Field>

    {#if form.checking}
      <p role="status" class="flex h-12 items-center gap-2.5 text-muted">
        <LoaderCircle size={16} class="animate-spin" aria-hidden />{t('add.checking')}
      </p>
    {:else if form.failure}
      <FailureNote failure={form.failure} />
    {:else if form.file}
      {@const Icon = typeIcons[fileType(form.name || form.file.name)]}
      <div role="status" class="flex items-center gap-3 rounded-xl bg-hover p-3">
        <span
          class="flex size-9 shrink-0 items-center justify-center rounded-[10px] bg-press text-muted"
        >
          <Icon size={18} aria-hidden />
        </span>
        <div class="min-w-0">
          <p dir="auto" class="text-side truncate font-medium">{form.name || form.file.name}</p>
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
          onbrowse={() => form.browse()}
          onchange={(folder) => (form.directory = folder)}
        />
      {/snippet}
    </Field>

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
      </div>
    </details>
  </div>

  {#snippet footer()}
    <Button kind="quiet" disabled={!ready} onclick={() => submit(false)}>{t('add.later')}</Button>
    <Button kind="primary" disabled={!ready} onclick={() => submit(true)}>{t('add.start')}</Button>
  {/snippet}
</Dialog>
