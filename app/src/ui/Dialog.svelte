<script lang="ts">
  import X from '@lucide/svelte/icons/x'
  import type { Snippet } from 'svelte'
  import { t } from '../lib/i18n.svelte'
  import IconButton from './IconButton.svelte'

  interface Props {
    title: string
    onclose: () => void
    /** Tailwind classes for the size. */
    size?: string
    children: Snippet
    /** Buttons at the bottom. */
    footer?: Snippet
    /** Enter in a text field does this. */
    onsubmit?: () => void
  }
  let { title, onclose, size = 'w-[30rem]', children, footer, onsubmit }: Props = $props()

  function open(dialog: HTMLDialogElement) {
    dialog.showModal()
  }
</script>

<dialog
  {@attach open}
  {onclose}
  onclick={(e) => e.target === e.currentTarget && e.currentTarget.close()}
  aria-label={title}
  class="m-auto max-h-[calc(100vh-4rem)] overflow-hidden max-w-[calc(100vw-2rem)] rounded-2xl border border-line bg-raised shadow-float backdrop:bg-[oklch(0_0_0/0.35)] open:animate-[rise_160ms_ease-out] open:backdrop:animate-[fade_160ms] {size}"
>
  <form
    method="dialog"
    class="flex max-h-[calc(100vh-4rem)] flex-col"
    onsubmit={(e) => {
      e.preventDefault()
      onsubmit?.()
    }}
  >
    <header class="flex items-center justify-between ps-5 pe-3 pt-3.5 pb-1">
      <h2 class="text-lg font-semibold">{title}</h2>
      <IconButton
        icon={X}
        label={t('action.close')}
        onclick={(e) => e.currentTarget.closest('dialog')?.close()}
      />
    </header>
    <div class="min-h-0 flex-1 overflow-y-auto px-5 py-3">{@render children()}</div>
    {#if footer}
      <footer class="flex justify-end gap-2 border-t border-line px-5 py-3.5">
        {@render footer()}
      </footer>
    {/if}
  </form>
</dialog>
