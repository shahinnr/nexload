<script lang="ts" generics="T extends string">
  import ChevronDown from '@lucide/svelte/icons/chevron-down'
  import type { HTMLSelectAttributes } from 'svelte/elements'

  interface Props extends Omit<HTMLSelectAttributes, 'onchange' | 'value'> {
    value: T
    options: [T, string][]
    onchange: (value: T) => void
  }
  let { value, options, onchange, class: extra = '', ...rest }: Props = $props()
</script>

<span class="relative inline-block shrink-0 {extra}">
  <select
    class="field appearance-none pe-8!"
    {value}
    onchange={(e) => onchange(e.currentTarget.value as T)}
    {...rest}
  >
    {#each options as [option, text] (option)}
      <option value={option} selected={option === value} class="bg-raised">{text}</option>
    {/each}
  </select>
  <ChevronDown
    size={15}
    aria-hidden
    class="pointer-events-none absolute inset-y-0 end-2.5 my-auto text-muted"
  />
</span>
