<script lang="ts">
  import type { AddForm } from '../lib/addform.svelte'
  import { t } from '../lib/i18n.svelte'
  import Button from '../ui/Button.svelte'

  interface Props {
    form: AddForm
    /** The user has decided and everything is done. */
    ondone: () => void
  }
  let { form, ondone }: Props = $props()
  const found = $derived(form.duplicate!)

  async function answer(choice: 'rename' | 'overwrite' | 'resume') {
    if (await form.answer(choice)) ondone()
  }

  /** The answers come before everything else. */
  const focus = (node: HTMLElement) => node.querySelector('button')?.focus()
</script>

<div {@attach focus} role="alert" class="w-full">
  <p>{t(found.id === null ? 'duplicate.disk' : 'duplicate.list')}</p>
  <p dir="auto" class="text-side truncate text-sm font-medium" title="{found.directory}\\{found.name}">
    {found.name}
  </p>
  <div class="mt-2.5 flex flex-wrap justify-end gap-2">
    {#if found.id !== null && found.state !== 'completed'}
      <Button kind="primary" disabled={form.busy} onclick={() => answer('resume')}>
        {t('duplicate.resume')}
      </Button>
    {/if}
    <Button disabled={form.busy} onclick={() => answer('rename')}>{t('duplicate.rename')}</Button>
    <Button disabled={form.busy} onclick={() => answer('overwrite')}>
      {t('duplicate.overwrite')}
    </Button>
    <Button disabled={form.busy} onclick={ondone}>{t('duplicate.skip')}</Button>
  </div>
</div>
