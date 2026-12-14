<script lang="ts">
  import { t } from '../lib/i18n.svelte'

  interface Props {
    id: string
    /** Bytes per second. */
    value: number
    onchange: (value: number) => void
  }
  let { id, value, onchange }: Props = $props()
  const MB = 1 << 20
</script>

<span class="flex shrink-0 items-center gap-2">
  <input
    {id}
    dir="ltr"
    type="number"
    min="0.1"
    step="0.1"
    class="field w-24!"
    value={+(value / MB).toFixed(2)}
    onchange={(e) => {
      const bytes = Math.round(Number(e.currentTarget.value) * MB)
      e.currentTarget.setAttribute('aria-invalid', String(bytes <= 0))
      if (bytes > 0) onchange(bytes)
    }}
  />
  <span class="text-sm text-muted">{t('unit.megabytesPerSecond')}</span>
</span>
