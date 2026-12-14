<script lang="ts">
  import { api } from '../lib/api'
  import { size, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'

  let { id, onclose }: { id: number; onclose: () => void } = $props()
  const item = $derived(store.get(id))

  async function restart() {
    // Closing takes the properties away.
    const chosen = id
    onclose()
    await store.run(() => api.restart(chosen))
  }
</script>

<Dialog title={t('restart.title')} {onclose} size="w-[27rem]" onsubmit={restart}>
  <p dir="auto" class="text-side mb-2 font-medium break-words">{item?.info.name}</p>
  {#if item && item.info.state !== 'completed' && item.downloaded}
    <p class="text-muted">{t('restart.text', { size: size(item.downloaded) })}</p>
  {/if}
  {#snippet footer()}
    <Button onclick={onclose}>{t('action.cancel')}</Button>
    <Button kind="primary" type="submit">{t('action.restart')}</Button>
  {/snippet}
</Dialog>
