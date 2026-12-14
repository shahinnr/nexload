<script lang="ts">
  import { t } from '../lib/i18n.svelte'
  import type { After } from '../lib/types'
  import Switch from '../ui/Switch.svelte'

  interface Props {
    value: After
    /** Opening every file would be a nuisance, so it is offered for single ones only. */
    single?: boolean
    onchange: (value: After) => void
  }
  let { value, single = false, onchange }: Props = $props()
  const set = (change: Partial<After>) => onchange({ ...value, ...change })
</script>

<Switch label={t('after.scan')} checked={value.scan} onchange={(scan) => set({ scan })} />
<Switch
  label={t('after.extract')}
  hint={t('after.extract.hint')}
  checked={value.extract}
  onchange={(extract) => set({ extract })}
/>
{#if value.extract}
  <Switch
    label={t('after.delete')}
    hint={t('after.delete.hint')}
    checked={value.deleteArchive}
    onchange={(deleteArchive) => set({ deleteArchive })}
  />
{/if}
{#if single}
  <Switch
    label={t('after.openFile')}
    checked={value.openFile}
    onchange={(openFile) => set({ openFile })}
  />
{/if}
<Switch
  label={t('after.openFolder')}
  checked={value.openFolder}
  onchange={(openFolder) => set({ openFolder })}
/>
