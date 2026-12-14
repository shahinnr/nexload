<script lang="ts">
  import X from '@lucide/svelte/icons/x'
  import { t } from '../lib/i18n.svelte'
  import { combination } from '../lib/shortcuts'
  import IconButton from '../ui/IconButton.svelte'

  interface Props {
    id: string
    value: string | null
    onchange: (value: string | null) => void
  }
  let { id, value, onchange }: Props = $props()
  let recording = $state(false)

  function onkeydown(event: KeyboardEvent) {
    if (!recording || event.key === 'Tab') return
    event.preventDefault()
    event.stopPropagation()
    const next = combination(event)
    if (event.key === 'Escape' || next) recording = false
    if (next && next !== value) onchange(next)
  }
</script>

<div class="flex shrink-0 items-center gap-1">
  <button
    {id}
    type="button"
    class="field w-40! text-center {recording ? 'text-accent' : ''}"
    onclick={() => (recording = true)}
    onblur={() => (recording = false)}
    {onkeydown}
  >
    {#if recording}
      {t('settings.hotkey.press')}
    {:else if value}
      <span dir="ltr">{value.replaceAll('+', ' + ')}</span>
    {:else}
      {t('settings.hotkey.none')}
    {/if}
  </button>
  {#if value}
    <IconButton icon={X} label={t('settings.hotkey.none')} onclick={() => onchange(null)} />
  {/if}
</div>
