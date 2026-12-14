<script lang="ts">
  import type { Component } from 'svelte'
  import type { HTMLButtonAttributes } from 'svelte/elements'

  interface Props extends HTMLButtonAttributes {
    icon: Component<{ size?: number; 'aria-hidden'?: boolean }>
    /** Read by screen readers and shown as a tooltip. */
    label: string
    size?: number
  }
  let { icon: Icon, label, size = 17, class: extra = '', ...rest }: Props = $props()
</script>

<button
  type="button"
  aria-label={label}
  title={label}
  class="inline-flex size-8 shrink-0 items-center justify-center rounded-lg text-muted transition-colors hover:bg-hover hover:text-text active:bg-press disabled:pointer-events-none disabled:opacity-40 {extra}"
  {...rest}
>
  <Icon {size} aria-hidden={true} />
</button>
