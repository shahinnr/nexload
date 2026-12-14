<script lang="ts">
  import { api } from '../lib/api'
  import { size, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Cap, Interface, Settings } from '../lib/types'
  import Field from '../ui/Field.svelte'
  import Select from '../ui/Select.svelte'
  import SpeedField from '../ui/SpeedField.svelte'
  import Switch from '../ui/Switch.svelte'

  const GB = 1 << 30
  const settings = $derived(store.settings)
  let interfaces = $state.raw<Interface[]>([])

  const isCustomDns = (dns: string) =>
    dns !== 'system' && !Object.values(store.app.dnsProviders).includes(dns)

  // Choosing "manual" or "other" first shows a field, and applies once that is filled in.
  let proxyMode = $state(store.settings.proxyMode)
  let customDns = $state(isCustomDns(store.settings.dns))

  /** If the program does not accept a text, the field says so until it is changed. */
  async function save(change: Partial<Settings>, input?: HTMLInputElement) {
    if ((await store.saveSettings(change)) || !input) return
    input.setAttribute('aria-invalid', 'true')
    input.addEventListener('input', () => input.removeAttribute('aria-invalid'), { once: true })
  }

  $effect(() => {
    const load = async () => {
      interfaces = await api.interfaces()
    }
    void store.run(load)
    const timer = setInterval(() => load().catch(console.error), 5000)
    return () => clearInterval(timer)
  })

  function saveCap(id: string, period: keyof Cap, gigabytes: string) {
    const old = settings.caps[id] ?? { session: null, day: null, month: null }
    const bytes = Math.round(Number(gigabytes) * GB)
    const cap = { ...old, [period]: bytes > 0 ? bytes : null }
    const { [id]: _, ...others } = settings.caps
    const empty = Object.values(cap).every((limit) => limit === null)
    void save({ caps: empty ? others : { ...others, [id]: cap } })
  }
</script>

<Field label={t('settings.proxy')} inline>
  {#snippet children(id)}
    <Select
      {id}
      class="w-56"
      value={proxyMode}
      options={[
        ['system', t('settings.proxy.system')],
        ['direct', t('settings.proxy.direct')],
        ['manual', t('settings.proxy.manual')],
      ]}
      onchange={(mode) => {
        proxyMode = mode
        if (mode !== 'manual' || settings.proxyUrl) void save({ proxyMode: mode })
      }}
    />
  {/snippet}
</Field>
{#if proxyMode === 'manual'}
  <Field label={t('settings.proxy.url')} hint={t('settings.proxy.hint')}>
    {#snippet children(id)}
      <input
        {id}
        dir="ltr"
        class="field"
        spellcheck="false"
        placeholder="http://127.0.0.1:8080"
        value={settings.proxyUrl}
        onchange={(e) => {
          const proxyUrl = e.currentTarget.value.trim()
          void save({ proxyUrl, proxyMode: 'manual' }, e.currentTarget)
        }}
      />
    {/snippet}
  </Field>
{/if}
<Field label={t('settings.dns')} inline>
  {#snippet children(id)}
    <Select
      {id}
      class="w-56"
      value={customDns ? 'custom' : settings.dns}
      options={[
        ['system', t('settings.dns.system')],
        ...Object.entries(store.app.dnsProviders)
          .sort()
          .map(([name, url]): [string, string] => [url, t('settings.dns.encrypted', { name })]),
        ['custom', t('settings.dns.custom')],
      ]}
      onchange={(dns) => {
        customDns = dns === 'custom'
        if (!customDns) void save({ dns })
      }}
    />
  {/snippet}
</Field>
{#if customDns}
  <Field label={t('settings.dns.url')}>
    {#snippet children(id)}
      <input
        {id}
        dir="ltr"
        class="field"
        spellcheck="false"
        placeholder="https://dns.example/dns-query"
        value={isCustomDns(settings.dns) ? settings.dns : ''}
        onchange={(e) => save({ dns: e.currentTarget.value.trim() }, e.currentTarget)}
      />
    {/snippet}
  </Field>
{/if}
<hr class="border-line" />
<Switch
  label={t('settings.bonding')}
  hint={t('settings.bonding.hint')}
  checked={settings.bonding}
  onchange={(bonding) => save({ bonding })}
/>
{#if settings.bonding}
  <Switch
    label={t('settings.mixVpn')}
    hint={t('settings.mixVpn.hint')}
    checked={settings.mixVpn}
    onchange={(mixVpn) => save({ mixVpn })}
  />
{/if}
<Field label={t('settings.metered')} inline>
  {#snippet children(id)}
    <Select
      {id}
      class="w-56"
      value={settings.metered}
      options={[
        ['normal', t('settings.metered.normal')],
        ['avoid', t('settings.metered.avoid')],
        ['limit', t('settings.metered.limit')],
      ]}
      onchange={(metered) => save({ metered })}
    />
  {/snippet}
</Field>
{#if settings.metered === 'limit'}
  <Field label={t('detail.limit')} inline>
    {#snippet children(id)}
      <SpeedField
        {id}
        value={settings.meteredLimit}
        onchange={(meteredLimit) => save({ meteredLimit })}
      />
    {/snippet}
  </Field>
{/if}
<section>
  <h3 class="mb-2 text-sm font-medium text-muted">{t('settings.interfaces')}</h3>
  <ul class="space-y-2">
    {#each interfaces as item (item.id)}
      <li class="space-y-2.5 rounded-xl border border-line p-3">
        <div class="flex flex-wrap items-baseline justify-between gap-x-4">
          <p class="font-medium">
            <bdi>{item.name}</bdi>
            {#if item.metered}
              <span class="ms-1 rounded bg-warn-soft px-1.5 py-0.5 text-xs text-warn">
                {t('settings.interface.metered')}
              </span>
            {/if}
          </p>
          <p class="text-xs text-muted tabular-nums">
            {t('settings.cap.used', {
              today: size(item.used.day),
              month: size(item.used.month),
            })}
            {#if item.remaining !== null}
              · {t('settings.cap.remaining', { size: size(item.remaining) })}
            {/if}
          </p>
        </div>
        <div class="grid grid-cols-3 items-end gap-3">
          {#each ['day', 'month', 'session'] as const as period (period)}
            {@const limit = settings.caps[item.id]?.[period]}
            <label class="text-xs text-muted">
              {t(`settings.cap.${period}`)} ({t('unit.gigabytes')})
              <input
                dir="ltr"
                type="number"
                min="0"
                step="0.1"
                class="field mt-1 text-text"
                placeholder={t('settings.cap.none')}
                value={limit ? +(limit / GB).toFixed(2) : ''}
                onchange={(e) => saveCap(item.id, period, e.currentTarget.value)}
              />
            </label>
          {/each}
        </div>
      </li>
    {:else}
      <li class="text-sm text-muted">{t('settings.interfaces.none')}</li>
    {/each}
  </ul>
</section>
