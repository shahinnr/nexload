<script lang="ts">
  import type { Snippet } from 'svelte'
  import { has, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Failure } from '../lib/types'

  interface Props {
    failure: Failure
    /** Nothing is broken; the user's own rules stopped the download. */
    mild?: boolean
    /** Buttons that help. */
    children?: Snippet
  }
  let { failure, mild = false, children }: Props = $props()
  const hint = $derived(`hint.${failure.kind}`)
</script>

<div role="alert" class="rounded-xl p-3 {mild ? 'bg-warn-soft' : 'bg-bad-soft'}">
  <p class="font-medium {mild ? 'text-warn' : 'text-bad'}">{store.explain(failure)}</p>
  <p class="mt-0.5 text-sm">{t(has(hint) ? hint : 'hint.internal')}</p>
  {#if children}<div class="mt-2.5 flex flex-wrap gap-2">{@render children()}</div>{/if}
  <details class="mt-2 text-xs text-muted">
    <summary class="w-fit rounded">{t('error.details')}</summary>
    <p dir="ltr" class="selectable mt-1 text-start break-words">{failure.message}</p>
  </details>
</div>
