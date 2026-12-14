<script lang="ts">
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'

  interface Props {
    id?: string
    value: string
    onbrowse: () => Promise<unknown>
    onchange: (value: string) => void
  }
  let { id, value, onbrowse, onchange }: Props = $props()
</script>

<div class="flex gap-2">
  <input
    {id}
    dir="ltr"
    class="field"
    spellcheck="false"
    {value}
    onchange={(e) => onchange(e.currentTarget.value.trim())}
  />
  <Button onclick={() => store.run(onbrowse)}>{t('action.browse')}</Button>
</div>
