<script lang="ts">
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'

  interface Props {
    id?: string
    /** For when there is no label to see. */
    label?: string
    value: string
    /** What applies while the field is empty. */
    placeholder?: string
    onbrowse: () => Promise<unknown>
    onchange: (value: string) => void
  }
  let { id, label, value, placeholder, onbrowse, onchange }: Props = $props()
</script>

<div class="flex gap-2">
  <input
    {id}
    dir="ltr"
    class="field"
    spellcheck="false"
    aria-label={label}
    {placeholder}
    {value}
    onchange={(e) => onchange(e.currentTarget.value.trim())}
  />
  <Button onclick={() => store.run(onbrowse)}>{t('action.browse')}</Button>
</div>
