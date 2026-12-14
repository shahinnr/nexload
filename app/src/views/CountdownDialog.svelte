<script lang="ts">
  import { api } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Countdown } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'

  let { countdown }: { countdown: Countdown } = $props()

  let now = $state(Date.now())
  $effect(() => {
    const timer = setInterval(() => (now = Date.now()), 250)
    return () => clearInterval(timer)
  })
  const seconds = $derived(Math.max(0, Math.ceil((countdown.at - now) / 1000)))

  // Whoever closes the question does not want the computer to turn off.
  const cancel = () => store.run(api.cancelCountdown)
</script>

<Dialog title={t('countdown.title')} onclose={cancel} size="w-[26rem]" onsubmit={cancel}>
  <p class="text-lg tabular-nums" role="timer">
    {t(`countdown.${countdown.action}`, { seconds })}
  </p>
  {#snippet footer()}
    <!-- svelte-ignore a11y_autofocus -->
    <Button autofocus kind="primary" type="submit">{t('action.cancel')}</Button>
  {/snippet}
</Dialog>
