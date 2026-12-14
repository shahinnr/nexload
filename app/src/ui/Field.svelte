<script lang="ts">
  import type { Snippet } from 'svelte'

  interface Props {
    label: string
    hint?: string
    /** Gets the ID to put on the input. */
    children: Snippet<[string]>
    /** Label and input next to each other. */
    inline?: boolean
  }
  let { label, hint, children, inline = false }: Props = $props()
  const id = $props.id()
</script>

<div class={inline ? 'flex items-center justify-between gap-4' : 'space-y-1'}>
  <div>
    <label for={id} class={inline ? '' : 'text-sm font-medium text-muted'}>{label}</label>
    {#if hint && inline}<p class="text-sm text-muted">{hint}</p>{/if}
  </div>
  {@render children(id)}
  {#if hint && !inline}<p class="text-sm text-muted">{hint}</p>{/if}
</div>
