<script lang="ts">
  import Clapperboard from '@lucide/svelte/icons/clapperboard'
  import { api } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'

  /** A web page is rarely what the user wants to keep. Perhaps it is a video in it. */
  let { url, onopened }: { url: string; onopened: () => void } = $props()

  async function look() {
    if (await store.run(() => api.lookForMedia(url))) onopened()
  }
</script>

<div role="status" class="flex items-center gap-3 rounded-xl bg-hover p-3">
  <p class="min-w-0 flex-1 text-sm">{t('add.page')}</p>
  <Button onclick={look}>
    <Clapperboard size={15} aria-hidden />{t('add.page.look')}
  </Button>
</div>
