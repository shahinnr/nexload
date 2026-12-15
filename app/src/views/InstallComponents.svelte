<script lang="ts">
  import type { Components } from '../lib/components.svelte'
  import { size, t } from '../lib/i18n.svelte'
  import Button from '../ui/Button.svelte'
  import Progress from '../ui/Progress.svelte'
  import FailureNote from './FailureNote.svelte'

  /** Says what the program needs for videos, and fetches it if the user agrees. */
  let { components, oninstalled }: { components: Components; oninstalled?: () => void } = $props()

  const progress = $derived(components.progress)
  const fraction = $derived(
    progress?.total ? Math.min(1, progress.downloaded / progress.total) : null,
  )

  async function install() {
    if (await components.install()) oninstalled?.()
  }
</script>

<div class="space-y-3 rounded-xl border border-line p-4">
  <div>
    <p class="font-medium">{t('components.missing')}</p>
    <p class="mt-1 text-sm text-muted">{t('components.why')}</p>
  </div>
  {#if components.busy === 'all'}
    <div role="status" class="space-y-2">
      <Progress value={fraction} tone="accent" label={t('components.installing')} />
      <p class="flex justify-between gap-3 text-sm text-muted tabular-nums">
        {#if progress}
          <span>
            {t('components.step', {
              name: components.list.find((c) => c.id === progress.component)?.name ?? '',
              step: progress.step + 1,
              steps: progress.steps,
            })}
          </span>
          <span>
            {#if fraction === 1}
              {t('components.unpacking')}
            {:else if progress.total}
              {t('status.of', { done: size(progress.downloaded), total: size(progress.total) })}
            {/if}
          </span>
        {:else}
          <span>{t('components.installing')}</span>
        {/if}
      </p>
    </div>
  {:else}
    {#if components.failure}<FailureNote failure={components.failure} />{/if}
    <Button kind="primary" onclick={install}>
      {t(components.failure ? 'action.retry' : 'components.install')}
    </Button>
  {/if}
</div>
