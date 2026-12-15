<!-- Each language is written in itself, to be found by whoever needs it. -->
<script lang="ts">
  import { t } from '../lib/i18n.svelte'
  import { all, codes, type Lang } from '../lib/languages'
  import { store } from '../lib/store.svelte'
  import Select from '../ui/Select.svelte'

  let { id }: { id: string } = $props()

  const options = $derived<['system' | Lang, string][]>([
    ['system', t('settings.language.system')],
    ...codes.map((code): [Lang, string] => [code, all[code].name]),
  ])
</script>

<Select
  {id}
  class="w-48"
  value={store.settings.language}
  {options}
  onchange={(language) => store.saveSettings({ language })}
/>
