<script lang="ts">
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
  <div class="space-y-4">
    <p dir="auto" class="text-side font-medium break-words">{store.get(id)?.info.name}</p>
    <p class="text-muted">{t('refresh.text')}</p>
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
