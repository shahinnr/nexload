<script lang="ts">
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import X from '@lucide/svelte/icons/x'
  import { api, asFailure, events } from './lib/api'
  import { Components } from './lib/components.svelte'
  import { host } from './lib/files'
  import { isolate, languageName, length, number, size, t } from './lib/i18n.svelte'
  import { automaticFolder } from './lib/addform.svelte'
  import { store } from './lib/store.svelte'
  import type { Failure, Media, MediaChoice, Subtitle, Wish } from './lib/types'
  import Button from './ui/Button.svelte'
  import Field from './ui/Field.svelte'
  import IconButton from './ui/IconButton.svelte'
  import FailureNote from './views/FailureNote.svelte'
  import FolderField from './views/FolderField.svelte'
  import InstallComponents from './views/InstallComponents.svelte'
  import Logo from './views/Logo.svelte'
  import Toasts from './views/Toasts.svelte'

  /** Larger videos only on request: they take much space and few screens show more. */
  const USUAL = 1080

  const components = new Components()
  let wish = $state.raw<Wish | null>(null)
  let media = $state.raw<Media | null>(null)
  let failure = $state.raw<Failure | null>(null)
  let chosen = $state(0)
  let title = $state('')
  let directory = $state('')
  let subtitles = $state.raw<ReadonlySet<number>>(new Set())
  let busy = $state(false)

  const choice = $derived(media?.choices[chosen])
  const groups = $derived(
    (['video', 'audio'] as const)
      .map((kind) => ({
        kind,
        choices: (media?.choices ?? []).flatMap((c, i) => (c.kind === kind ? [{ c, i }] : [])),
      }))
      .filter(({ choices }) => choices.length),
  )
  const folder = $derived.by(() => {
    const category = store.categoryOf(`x.${choice?.extension ?? ''}`)
    return store.settings.sortByType ? automaticFolder(category) : store.settings.downloadFolder
  })
  const update = $derived(components.list.find((c) => c.id === 'ytdlp' && c.update))
  const mayHelp = $derived(['component_failed', 'media_unsupported'].includes(failure?.kind ?? ''))

  async function look() {
    failure = null
    media = null
    wish = await api.nextMedia().catch(() => null)
    if (!wish) return
    const { id } = wish
    title = wish.title ?? ''
    subtitles = new Set()
    try {
      const found = await api.inspectMedia(id)
      if (wish?.id !== id) return
      title = found.title || title
      const usual = found.choices.findIndex((c) => c.height !== null && c.height <= USUAL)
      chosen = Math.max(0, usual)
      media = found
    } catch (error) {
      if (wish?.id === id) failure = asFailure(error)
    }
  }

  function listen() {
    void look()
    const stopComponents = components.listen()
    const stop = events.reopened(() => void look())
    return () => {
      stopComponents()
      void stop.then((f) => f())
    }
  }

  const close = () => void store.run(api.closeMedia)

  async function submit(start: boolean) {
    if (!wish || !choice || busy) return
    const request = {
      id: wish.id,
      choice: chosen,
      subtitles: choice.subtitles ? [...subtitles] : [],
      title: title.trim() || null,
      directory: directory || null,
      start,
    }
    busy = true
    if (await store.run(() => api.downloadMedia(request))) close()
    busy = false
  }

  async function updateAndLook() {
    if (await components.install('ytdlp')) await look()
  }

  function toggle(index: number) {
    const next = new Set(subtitles)
    if (!next.delete(index)) next.add(index)
    subtitles = next
  }

  async function browse() {
    const picked = await api.pickFolder(directory || folder)
    if (picked) directory = picked
  }

  function name(c: MediaChoice): string {
    if (c.name) return c.name
    if (c.height) {
      // As people write it: "1080p60", but nobody writes "1080p25".
      return `${c.height}p${c.fps && c.fps > 40 ? c.fps : ''}`
    }
    if (c.kind === 'audio' && c.extension === 'mp3') return 'MP3'
    if (c.kind === 'audio') return t('media.original')
    return c.bitrate ? t('media.bitrate', { rate: Math.round(c.bitrate / 1000) }) : t('media.best')
  }

  function facts(c: MediaChoice): string {
    const rate = c.kind === 'audio' && c.bitrate && Math.round(c.bitrate / 1000)
    // Whatever becomes an MP3 gets a bit rate of its own.
    const bitrate = rate && c.extension !== 'mp3' && t('media.bitrate', { rate })
    const format = c.kind === 'audio' && c.extension === 'mp3' ? null : c.extension.toUpperCase()
    return [format, c.codec, bitrate].filter(Boolean).map(isolate).join(' · ')
  }

  const subtitleName = (s: Subtitle) =>
    languageName(s.language, s.name) + (s.automatic ? ` (${t('media.automatic')})` : '')
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} />

<main class="h-full">
  <form
    {@attach listen}
    class="flex h-full flex-col bg-surface"
    onsubmit={(e) => {
      e.preventDefault()
      void submit(true)
    }}
  >
    <header data-tauri-drag-region class="flex h-11 shrink-0 items-center gap-2.5 ps-4 pe-2">
      <h1 class="pointer-events-none flex min-w-0 flex-1 items-center gap-2.5 text-sm font-semibold">
        <Logo />{t('media.title')}
        {#if wish}
          <bdi class="truncate font-normal text-muted">{host(wish.url)}</bdi>
        {/if}
      </h1>
      <IconButton icon={X} label={t('action.close')} onclick={close} />
    </header>

    <div class="min-h-0 flex-1 space-y-4 overflow-y-auto px-4 pt-1 pb-4">
      {#if media}
        <Field label={t('media.name')}>
          {#snippet children(id)}
            <input
              {id}
              dir="auto"
              class="field"
              spellcheck="false"
              placeholder="video"
              bind:value={title}
            />
          {/snippet}
        </Field>
        {#if media.seconds}
          <p class="text-sm text-muted tabular-nums">
            {t('media.length', { time: length(media.seconds) })}
          </p>
        {/if}
        {#each groups as { kind, choices } (kind)}
          <fieldset>
            <legend class="mb-1.5 text-sm font-medium text-muted">{t(`media.${kind}`)}</legend>
            <div class="space-y-1">
              {#each choices as { c, i } (i)}
                <label
                  class="flex h-10 items-center gap-3 rounded-xl border px-3 transition-colors has-focus-visible:outline-2 has-focus-visible:outline-accent {chosen ===
                  i
                    ? 'border-accent bg-accent-soft'
                    : 'border-line hover:bg-hover'}"
                >
                  <input type="radio" name="choice" value={i} bind:group={chosen} class="sr-only" />
                  <bdi class="max-w-60 truncate font-medium">{name(c)}</bdi>
                  <bdi class="min-w-0 flex-1 truncate text-sm text-muted">{facts(c)}</bdi>
                  <span class="shrink-0 text-sm tabular-nums">
                    {#if c.size === null}
                      <span class="text-muted">{t('status.unknownSize')}</span>
                    {:else}
                      {c.estimated ? t('media.about', { size: size(c.size, false) }) : size(c.size)}
                    {/if}
                  </span>
                </label>
              {/each}
            </div>
          </fieldset>
        {/each}
        {#if media.subtitles.length}
          <fieldset disabled={!choice?.subtitles} class="disabled:opacity-45">
            <legend class="mb-1.5 text-sm font-medium text-muted">{t('media.subtitles')}</legend>
            <div class="flex max-h-32 flex-wrap gap-1.5 overflow-y-auto">
              {#each media.subtitles as subtitle, i (i)}
                <label
                  class="flex h-8 items-center gap-2 rounded-lg border px-2.5 text-sm has-focus-visible:outline-2 has-focus-visible:outline-accent {subtitles.has(
                    i,
                  )
                    ? 'border-accent bg-accent-soft'
                    : 'border-line hover:bg-hover'}"
                >
                  <input
                    type="checkbox"
                    class="sr-only"
                    checked={subtitles.has(i)}
                    onchange={() => toggle(i)}
                  />
                  <bdi>{subtitleName(subtitle)}</bdi>
                </label>
              {/each}
            </div>
          </fieldset>
        {/if}
        <Field label={t('add.folder')}>
          {#snippet children(id)}
            <FolderField
              {id}
              value={directory}
              placeholder={folder}
              onbrowse={browse}
              onchange={(value) => (directory = value)}
            />
          {/snippet}
        </Field>
      {:else if failure?.kind === 'component_missing' || components.busy === 'all'}
        <InstallComponents {components} oninstalled={look} />
      {:else if failure}
        <FailureNote {failure}>
          {#if mayHelp && update?.update}
            <Button kind="primary" disabled={components.busy !== null} onclick={updateAndLook}>
              {#if components.busy}<LoaderCircle size={15} class="animate-spin" aria-hidden />{/if}
              {t('media.update')}
            </Button>
          {/if}
          <Button disabled={components.busy !== null} onclick={look}>{t('action.retry')}</Button>
        </FailureNote>
        {#if components.failure}<FailureNote failure={components.failure} />{/if}
      {:else}
        <div role="status" class="flex flex-col items-center gap-3 pt-28 text-muted">
          <LoaderCircle size={26} class="animate-spin text-accent" aria-hidden />
          <p>{t('media.looking')}</p>
          {#if wish?.title}
            <p dir="auto" class="line-clamp-2 max-w-80 text-center text-sm">{wish.title}</p>
          {/if}
        </div>
      {/if}
    </div>

    {#if media}
      <footer class="flex items-center justify-end gap-2 border-t border-line px-4 py-3.5">
        {#if choice?.size}
          <p class="me-auto text-sm text-muted tabular-nums" aria-live="polite">
            {choice.estimated ? t('media.about', { size: size(choice.size, false) }) : size(choice.size)}
            {#if choice.subtitles && subtitles.size}
              · {t('media.subtitles')}: {number(subtitles.size)}
            {/if}
          </p>
        {/if}
        <Button disabled={busy} onclick={() => submit(false)}>{t('add.later')}</Button>
        <Button kind="primary" type="submit" disabled={busy}>{t('add.start')}</Button>
      </footer>
    {/if}
  </form>
</main>
<Toasts />
