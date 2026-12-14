<script lang="ts">
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import X from '@lucide/svelte/icons/x'
  import { AddForm } from './lib/addform.svelte'
  import { api, events } from './lib/api'
  import { size, t } from './lib/i18n.svelte'
  import { store } from './lib/store.svelte'
  import Button from './ui/Button.svelte'
  import IconButton from './ui/IconButton.svelte'
  import DuplicateQuestion from './views/DuplicateQuestion.svelte'
  import FolderField from './views/FolderField.svelte'
  import Logo from './views/Logo.svelte'
  import Toasts from './views/Toasts.svelte'

  const form = new AddForm()
  let field: HTMLInputElement

  async function fill() {
    const url = await api.clipboardUrl().catch(() => null)
    if (url) form.setUrl(url, 0)
    field.select()
  }

  function listen() {
    void fill()
    const stop = events.reopened(() => void fill())
    return () => void stop.then((f) => f())
  }

  const close = () => void store.run(api.closeQuickAdd)

  async function submit() {
    if (!form.duplicate && (await form.submit(true))) close()
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} />

<form
  {@attach listen}
  class="flex h-full flex-col bg-surface"
  onsubmit={(e) => {
    e.preventDefault()
    void submit()
  }}
>
  <header data-tauri-drag-region class="flex h-11 shrink-0 items-center gap-2.5 ps-4 pe-2">
    <span class="pointer-events-none flex flex-1 items-center gap-2.5 text-sm font-semibold">
      <Logo />{t('quick.title')}
    </span>
    <IconButton icon={X} label={t('action.close')} onclick={close} />
  </header>
  <div class="flex-1 space-y-2.5 px-4 pt-1">
    <input
      bind:this={field}
      dir="ltr"
      class="field h-10! text-lg!"
      spellcheck="false"
      aria-label={t('add.url')}
      placeholder={t('add.url.placeholder')}
      value={form.url}
      oninput={(e) => form.setUrl(e.currentTarget.value)}
    />
    <p role="status" class="flex h-5 items-center gap-2 text-sm text-muted">
      {#if form.checking}
        <LoaderCircle size={14} class="animate-spin" aria-hidden />{t('add.checking')}
      {:else if form.failure}
        <span class="truncate text-bad" title={form.failure.message}>
          {store.explain(form.failure)}
        </span>
      {:else if form.file}
        <span dir="auto" class="truncate text-text">{form.file.name}</span>
        <span class="shrink-0 tabular-nums">
          {form.file.total === null ? t('status.unknownSize') : size(form.file.total)}
        </span>
      {/if}
    </p>
    {#if !form.duplicate}
      <FolderField
        label={t('add.folder')}
        value={form.directory}
        placeholder={form.folder}
        onbrowse={() => form.browse()}
        onchange={(folder) => (form.directory = folder)}
      />
    {/if}
  </div>
  <footer class="flex justify-end px-4 pt-2 pb-4">
    {#if form.duplicate}
      <DuplicateQuestion {form} ondone={close} />
    {:else}
      <Button kind="primary" type="submit" disabled={!form.valid || form.busy}>
        {t('add.start')}
      </Button>
    {/if}
  </footer>
</form>
<Toasts />
