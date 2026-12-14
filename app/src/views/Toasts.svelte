<script lang="ts">
  import X from '@lucide/svelte/icons/x'
  import { api } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import IconButton from '../ui/IconButton.svelte'

  const tones = { good: 'bg-good', bad: 'bg-bad', info: 'bg-accent' }

  /** Moves to the front again for each message, to be visible above open dialogs. */
  function raise(region: HTMLElement) {
    $effect(() => {
      const any = store.toasts.length > 0
      if (region.matches(':popover-open')) region.hidePopover()
      if (any) region.showPopover()
    })
  }
</script>

<div
  {@attach raise}
  popover="manual"
  role="status"
  aria-live="polite"
  class="pointer-events-none fixed inset-auto end-4 bottom-4 m-0 w-80 space-y-2 overflow-visible bg-transparent text-text"
>
  {#each store.toasts as toast (toast.id)}
    <div
      class="pointer-events-auto flex animate-[rise_160ms_ease-out] items-center gap-3 rounded-xl border border-line bg-raised py-2 ps-3.5 pe-2 shadow-float"
    >
      <span class="size-2 shrink-0 rounded-full {tones[toast.kind]}"></span>
      <div class="min-w-0 flex-1 py-1">
        <p class="line-clamp-2 break-words">{toast.text}</p>
        {#if toast.detail}
          <p class="selectable line-clamp-2 text-xs break-words text-muted">{toast.detail}</p>
        {/if}
      </div>
      {#if toast.open !== undefined}
        {@const id = toast.open}
        <Button kind="quiet" onclick={() => store.run(() => api.openFile(id))}>
          {t('action.open')}
        </Button>
      {/if}
      <IconButton
        icon={X}
        size={15}
        label={t('toast.dismiss')}
        onclick={() => store.dismiss(toast.id)}
      />
    </div>
  {/each}
</div>
