<script lang="ts">
  import ExternalLink from '@lucide/svelte/icons/external-link'
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import { untrack } from 'svelte'
  import { api, asFailure } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Failure } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'
  import Field from '../ui/Field.svelte'
  import FailureNote from './FailureNote.svelte'

  let { id, onclose }: { id: number; onclose: () => void } = $props()
  let url = $state('')
  let busy = $state(false)
  let failure = $state.raw<Failure | null>(null)
  /** An extension can send us the new link. `null` until we know. */
  let connected = $state<boolean | null>(null)
  let waiting = $state(false)

  const before = untrack(() => store.get(id)?.info.url)
  $effect(() => {
    // The browser has sent the new link, or the download was removed.
    if (store.get(id)?.info.url !== before) onclose()
  })

  function look() {
    void api
      .browsers()
      .catch(() => [])
      .then((browsers) => (connected = browsers.some(({ extension }) => extension)))
    return () => {
      if (waiting) void api.stopAwaitingLink()
    }
  }

  async function openPage() {
    failure = null
    waiting = true
    try {
      await api.awaitLink(id)
    } catch (error) {
      waiting = false
      failure = asFailure(error)
    }
  }

  async function refresh() {
    if (!url.trim() || busy) return
    busy = true
    failure = null
    try {
      await api.refreshLink(id, url.trim())
      onclose()
    } catch (error) {
      failure = asFailure(error)
    } finally {
      busy = false
    }
  }
</script>

<Dialog title={t('refresh.title')} {onclose} size="w-[32rem]" onsubmit={refresh}>
  <div class="space-y-4" {@attach look}>
    <p dir="auto" class="text-side font-medium break-words">{store.get(id)?.info.name}</p>
    {#if connected}
      <p class="text-muted">{t('refresh.auto')}</p>
      <div class="flex min-h-8 items-center gap-3">
        <Button onclick={openPage}>
          <ExternalLink size={15} aria-hidden />{t('refresh.open')}
        </Button>
        {#if waiting}
          <p role="status" class="flex items-center gap-2 text-sm text-muted">
            <LoaderCircle size={14} class="animate-spin" aria-hidden />{t('refresh.waiting')}
          </p>
        {/if}
      </div>
      <p class="text-muted">{t('refresh.orPaste')}</p>
    {:else if connected === false}
      <p class="text-muted">{t('refresh.text')}</p>
      <p class="text-sm text-muted">
        {t('refresh.connect')}
        <button
          type="button"
          class="font-medium text-accent hover:underline"
          onclick={() => (store.panel = { name: 'settings', page: 'browser' })}
        >
          {t('settings.browser')}
        </button>
      </p>
    {/if}
    <Field label={t('add.url')}>
      {#snippet children(field)}
        <!-- svelte-ignore a11y_autofocus -->
        <input
          id={field}
          autofocus
          dir="ltr"
          class="field"
          spellcheck="false"
          placeholder={t('add.url.placeholder')}
          bind:value={url}
        />
      {/snippet}
    </Field>
    {#if failure}<FailureNote {failure} />{/if}
  </div>
  {#snippet footer()}
    <Button onclick={onclose}>{t('action.cancel')}</Button>
    <Button kind="primary" type="submit" disabled={!url.trim() || busy}>
      {t('refresh.confirm')}
    </Button>
  {/snippet}
</Dialog>
