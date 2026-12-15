<script lang="ts">
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import X from '@lucide/svelte/icons/x'
  import { AddForm } from './lib/addform.svelte'
  import { api, events } from './lib/api'
  import { number, size, t } from './lib/i18n.svelte'
  import { store } from './lib/store.svelte'
  import type { Handoff } from './lib/types'
  import Button from './ui/Button.svelte'
  import IconButton from './ui/IconButton.svelte'
  import DuplicateQuestion from './views/DuplicateQuestion.svelte'
  import FolderField from './views/FolderField.svelte'
  import Logo from './views/Logo.svelte'
  import Toasts from './views/Toasts.svelte'

  const form = new AddForm()
  let field: HTMLInputElement

  /** What a browser has passed on. Otherwise the link comes from the clipboard. */
  let handoff = $state.raw<Handoff | null>(null)

  async function fill() {
    const next = await api.nextHandoff().catch(() => null)
    const same = next !== null && next.id === handoff?.id
    handoff = next
    // Another one lines up while the user still decides about this one.
    if (same) return
    form.directory = ''
    if (next) form.setUrl(next.url, 0, next.id)
    else {
      const url = await api.clipboardUrl().catch(() => null)
      if (url) form.setUrl(url, 0)
    }
    field.select()
  }

  function listen() {
    void fill()
    const stop = events.reopened(() => void fill())
    return () => void stop.then((f) => f())
  }

  const close = () => void store.run(() => api.closeQuickAdd(handoff?.id ?? null))

  async function look() {
    if (await store.run(() => api.lookForMedia(form.url))) close()
  }

  async function submit(start = true) {
    if (!form.duplicate && (await form.submit(start))) close()
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} />

<main class="h-full">
  <form
    {@attach listen}
    class="flex h-full flex-col bg-surface"
    onsubmit={(e) => {
      e.preventDefault()
      void submit()
    }}
  >
    <header data-tauri-drag-region class="flex h-11 shrink-0 items-center gap-2.5 ps-4 pe-2">
      <h1 class="pointer-events-none flex flex-1 items-center gap-2.5 text-sm font-semibold">
        <Logo />{t(handoff ? 'quick.browser' : 'quick.title')}
        {#if handoff?.more}
          <span class="rounded-full bg-accent-soft px-2 text-xs font-medium text-accent">
            {t('quick.more', { count: number(handoff.more) })}
          </span>
        {/if}
      </h1>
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
      <p role="status" class="flex min-h-5 items-center gap-2 text-sm text-muted">
        {#if form.checking}
          <LoaderCircle size={14} class="animate-spin" aria-hidden />{t('add.checking')}
        {:else if form.failure}
          <span class="line-clamp-2 leading-tight" title={form.failure.message}>
            <span class="text-bad">{store.explain(form.failure)}</span>
            {store.advise(form.failure)}
          </span>
        {:else if form.file?.page}
          <span class="min-w-0 flex-1 truncate">{t('add.page')}</span>
          <button
            type="button"
            class="shrink-0 rounded font-medium text-accent hover:underline"
            onclick={look}
          >
            {t('add.page.look')}
          </button>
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
    <footer class="flex justify-end gap-2 px-4 pt-2 pb-4">
      {#if form.duplicate}
        <DuplicateQuestion {form} ondone={close} />
      {:else}
        <Button disabled={!form.valid || form.busy} onclick={() => submit(false)}>
          {t('add.later')}
        </Button>
        <Button kind="primary" type="submit" disabled={!form.valid || form.busy}>
          {t('add.start')}
        </Button>
      {/if}
    </footer>
  </form>
</main>
<Toasts />
