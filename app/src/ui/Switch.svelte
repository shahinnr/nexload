<script lang="ts">
  interface Props {
    checked: boolean
    onchange: (checked: boolean) => void
    label: string
    hint?: string
    disabled?: boolean
  }
  let { checked, onchange, label, hint, disabled = false }: Props = $props()
  const id = $props.id()
</script>

<div class="flex items-center justify-between gap-6 {disabled ? 'opacity-45' : ''}">
  <div>
    <label id="{id}-label" for={id}>{label}</label>
    {#if hint}<p id="{id}-hint" class="text-sm text-muted">{hint}</p>{/if}
  </div>
  <button
    {id}
    type="button"
    role="switch"
    aria-checked={checked}
    aria-labelledby="{id}-label"
    aria-describedby={hint ? `${id}-hint` : undefined}
    {disabled}
    onclick={() => onchange(!checked)}
    class="relative h-5 w-9 shrink-0 rounded-full border transition-colors {checked
      ? 'border-transparent bg-accent-fill'
      : 'border-line-strong bg-field'}"
  >
    <span
      class="absolute inset-y-0 my-auto size-3 rounded-full transition-[inset-inline-start] {checked
        ? 'start-[1.2rem] bg-white'
        : 'start-[0.2rem] bg-muted'}"
    ></span>
  </button>
</div>
