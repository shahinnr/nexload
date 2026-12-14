<script lang="ts">
  import { api } from '../lib/api'
  import { plural, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'

  let { ids, onclose }: { ids: number[]; onclose: () => void } = $props()
  let files = $state(false)
  const finished = $derived(ids.some((id) => store.get(id)?.info.state === 'completed'))

  async function remove() {
    // Closing takes the properties away.
    const chosen = ids
    onclose()
    await store.run(() => api.remove(chosen, files))
  }
</script>

<Dialog title={plural('remove.title', ids.length)} {onclose} size="w-[27rem]" onsubmit={remove}>
  {#if ids.length === 1}
    <p dir="auto" class="text-side mb-2 font-medium break-words">{store.get(ids[0]!)?.info.name}</p>
  {/if}
  <p class="text-muted">{t('remove.text')}</p>
  {#if finished}
    <label class="mt-3 flex items-center gap-2.5">
      <input type="checkbox" class="size-4 accent-accent-fill" bind:checked={files} />
      {t('remove.files')}
    </label>
  {/if}
  {#snippet footer()}
    <Button onclick={onclose}>{t('action.cancel')}</Button>
    <Button kind="danger" type="submit">{t('remove.confirm')}</Button>
  {/snippet}
</Dialog>
