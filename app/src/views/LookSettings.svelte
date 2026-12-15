<!-- Theme, colour and background of the window. Also part of the introduction. -->
<script lang="ts">
  import Check from '@lucide/svelte/icons/check'
  import Pipette from '@lucide/svelte/icons/pipette'
  import { percent, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import { isPreset, presetNames, sample } from '../lib/theme'
  import type { Settings } from '../lib/types'
  import Choice from '../ui/Choice.svelte'
  import Field from '../ui/Field.svelte'
  import Switch from '../ui/Switch.svelte'

  /** Only the most important, for the introduction. */
  let { brief = false }: { brief?: boolean } = $props()

  const settings = $derived(store.settings)
  const save = (change: Partial<Settings>) => store.saveSettings(change)

  const custom = $derived(isPreset(settings.color) ? null : settings.color)
  const dot =
    'flex size-7 items-center justify-center rounded-full text-white outline-offset-2 transition-transform hover:scale-110'
</script>

<Choice
  label={t('settings.theme')}
  value={settings.theme}
  options={[
    ['light', t('settings.theme.light')],
    ['dark', t('settings.theme.dark')],
    ['system', t('settings.theme.system')],
  ]}
  onchange={(theme) => save({ theme })}
>
  {#snippet picture(theme)}
    <span class="look look-{theme}" style:--sample={sample(settings.color)}></span>
  {/snippet}
</Choice>

<fieldset class="min-w-0">
  <legend class="pb-2 text-sm font-medium text-muted">{t('settings.color')}</legend>
  <div class="flex flex-wrap gap-2.5">
    {#each presetNames as name (name)}
      <label class={dot} style:background={sample(name)} title={t(`color.${name}`)}>
        <input
          type="radio"
          name="color"
          class="sr-only"
          aria-label={t(`color.${name}`)}
          checked={settings.color === name}
          onchange={() => save({ color: name })}
        />
        {#if settings.color === name}<Check size={15} strokeWidth={3} aria-hidden />{/if}
      </label>
    {/each}
    <label
      class="{dot} relative {custom ? '' : 'border border-line-strong text-muted!'}"
      style:background={custom ? sample(custom) : undefined}
      title={t('settings.color.custom')}
    >
      <input
        type="color"
        class="absolute inset-0 size-full cursor-pointer opacity-0"
        aria-label={t('settings.color.custom')}
        value={custom ?? '#4f5bd5'}
        onchange={(e) => save({ color: e.currentTarget.value })}
      />
      <Pipette size={13} aria-hidden />
    </label>
  </div>
</fieldset>

{#if !brief}
  <Switch
    label={t('settings.tint')}
    hint={t('settings.tint.hint')}
    checked={settings.tint}
    onchange={(tint) => save({ tint })}
  />
{/if}

<Choice
  label={t('settings.background')}
  hint={t(store.app.backdrops ? 'settings.background.hint' : 'settings.background.unavailable')}
  value={store.app.backdrops ? settings.background : 'solid'}
  disabled={!store.app.backdrops}
  options={[
    ['solid', t('settings.background.solid')],
    ['mica', t('settings.background.mica')],
    ['glass', t('settings.background.glass')],
  ]}
  onchange={(background) => save({ background })}
>
  {#snippet picture(background)}
    <span class="look look-{background}" style:--sample={sample(settings.color)}></span>
  {/snippet}
</Choice>

{#if store.app.backdrops && settings.background === 'glass'}
  <Field label={t('settings.transparency')} inline>
    {#snippet children(id)}
      <span class="flex shrink-0 items-center gap-3">
        <input
          {id}
          type="range"
          min="0"
          max="100"
          step="5"
          class="w-44 accent-accent-fill"
          value={settings.transparency}
          onchange={(e) => save({ transparency: Number(e.currentTarget.value) })}
        />
        <output for={id} class="w-12 text-end text-sm text-muted tabular-nums">
          {percent(settings.transparency / 100, 0)}
        </output>
      </span>
    {/snippet}
  </Field>
{/if}

<style>
  /* A small window, drawn with the colours that the choice would give. */
  .look {
    --back: oklch(0.965 0.004 270);
    --front: oklch(1 0 0);
    --ink: oklch(0.6 0.01 270 / 0.45);
    position: relative;
    display: block;
    height: 3.5rem;
    overflow: hidden;
    border-radius: 0.5rem;
    background: var(--back);
  }
  .look::before {
    position: absolute;
    inset: 0.625rem 0 0 1.75rem;
    border-start-start-radius: 0.375rem;
    background: var(--front);
    content: '';
  }
  .look::after {
    position: absolute;
    inset-block-start: 1.125rem;
    inset-inline: 2.375rem 0.75rem;
    height: 1.625rem;
    background:
      linear-gradient(var(--sample) 0 0) 0 0 / 45% 0.3125rem no-repeat,
      linear-gradient(var(--ink) 0 0) 0 50% / 100% 0.3125rem no-repeat,
      linear-gradient(var(--ink) 0 0) 0 100% / 70% 0.3125rem no-repeat;
    content: '';
  }
  .look-dark {
    --back: oklch(0.2 0.008 270);
    --front: oklch(0.27 0.009 270);
  }
  .look-system {
    --back: linear-gradient(105deg, oklch(0.965 0.004 270) 50%, oklch(0.2 0.008 270) 50%);
    --front: linear-gradient(105deg, oklch(1 0 0) 42%, oklch(0.27 0.009 270) 42%);
  }
  .look-solid {
    --back: var(--window);
    --front: var(--paper);
  }
  .look-mica {
    --back: linear-gradient(120deg, oklch(0.8 0.06 230 / 0.5), oklch(0.8 0.06 330 / 0.5));
    --front: var(--paper);
  }
  .look-glass {
    --back: linear-gradient(120deg, oklch(0.72 0.14 230), oklch(0.72 0.15 330));
    --front: color-mix(in oklab, var(--paper) 45%, transparent);
  }
</style>
