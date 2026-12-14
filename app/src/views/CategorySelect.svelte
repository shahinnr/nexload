<script lang="ts">
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Select from '../ui/Select.svelte'

  interface Props {
    id: string
    /** Empty is the one that fits the file. */
    value: string
    /** The category that fits, if it is known yet. */
    fitting?: string
    onchange: (id: string) => void
  }
  let { id, value, fitting, onchange }: Props = $props()

  const automatic = $derived.by(() => {
    const category = fitting && store.category(fitting)
    return category
      ? t('add.category.found', { name: store.categoryName(category) })
      : t('add.category.auto')
  })
</script>

<Select
  {id}
  class="w-full"
  {value}
  options={[
    ['', automatic],
    ...store.settings.categories.map((c) => [c.id, store.categoryName(c)] as [string, string]),
  ]}
  {onchange}
/>
