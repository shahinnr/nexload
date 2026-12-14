<script lang="ts">
  import type { Snippet } from 'svelte'
  import type { HTMLButtonAttributes } from 'svelte/elements'

  interface Props extends HTMLButtonAttributes {
    kind?: 'primary' | 'normal' | 'quiet' | 'danger'
    children: Snippet
  }
  let { kind = 'normal', children, class: extra = '', ...rest }: Props = $props()

  const kinds = {
    primary: 'bg-accent-fill text-white hover:bg-accent-hover',
    normal: 'border border-line-strong bg-field hover:bg-hover active:bg-press',
    quiet: 'hover:bg-hover active:bg-press',
    danger: 'bg-bad-soft text-bad hover:bg-bad hover:text-surface',
  }
</script>

<button
  type="button"
  class="inline-flex h-8 shrink-0 items-center justify-center gap-2 rounded-lg px-3 font-medium whitespace-nowrap transition-colors disabled:pointer-events-none disabled:opacity-45 {kinds[
    kind
  ]} {extra}"
  {...rest}
>
  {@render children()}
</button>
