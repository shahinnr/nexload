<script lang="ts">
  interface Props {
    /** From 0 to 1, or `null` if nobody knows how much is left. */
    value: number | null
    tone: 'accent' | 'good' | 'warn' | 'bad' | 'muted'
    label: string
  }
  let { value, tone, label }: Props = $props()

  const tones = {
    accent: 'bg-accent',
    good: 'bg-good',
    warn: 'bg-warn',
    bad: 'bg-bad',
    muted: 'bg-muted',
  }
</script>

<div
  role="progressbar"
  aria-label={label}
  aria-valuemin={0}
  aria-valuemax={100}
  aria-valuenow={value === null ? undefined : Math.floor(value * 100)}
  class="h-1 overflow-hidden rounded-full bg-press"
>
  {#if value === null}
    <div class="h-full w-2/5 animate-[slide_1.6s_ease-in-out_infinite] rounded-full {tones[tone]}"></div>
  {:else}
    <div class="h-full rounded-full {tones[tone]}" style:width="{value * 100}%"></div>
  {/if}
</div>
