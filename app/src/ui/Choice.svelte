<!-- A few choices next to each other, each with a picture. -->
<script lang="ts" generics="T extends string">
  import type { Snippet } from 'svelte'

  interface Props {
    label: string
    hint?: string
    value: T
    options: [T, string][]
    onchange: (value: T) => void
    picture: Snippet<[T]>
    disabled?: boolean
  }
  let { label, hint, value, options, onchange, picture, disabled = false }: Props = $props()
  const id = $props.id()
</script>

<fieldset class="min-w-0" {disabled} aria-describedby={hint ? `${id}-hint` : undefined}>
  <legend class="pb-2 text-sm font-medium text-muted">{label}</legend>
  <div class="grid grid-cols-3 gap-3 {disabled ? 'opacity-45' : ''}">
    {#each options as [option, text] (option)}
      <label class="group text-center text-sm">
        <!-- The arrow keys move between the choices, as everywhere. -->
        <input
          type="radio"
          name={id}
          class="sr-only"
          checked={option === value}
          onchange={() => onchange(option)}
        />
        <span
          class="block rounded-xl border-2 p-1 transition-colors group-has-focus-visible:outline-2 group-has-focus-visible:outline-offset-2 group-has-focus-visible:outline-accent {option ===
          value
            ? 'border-accent'
            : 'border-line group-hover:border-line-strong'}"
        >
          {@render picture(option)}
        </span>
        <span class="mt-1 block {option === value ? 'font-medium' : 'text-muted'}">{text}</span>
      </label>
    {/each}
  </div>
  {#if hint}<p id="{id}-hint" class="pt-1.5 text-sm text-muted">{hint}</p>{/if}
</fieldset>
