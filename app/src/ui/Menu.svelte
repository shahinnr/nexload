<script lang="ts" module>
  import type { Component } from 'svelte'

  export interface MenuItem {
    label: string
    icon: Component<{ size?: number }>
    run: () => void
    danger?: boolean
    /** Draws a line above. */
    apart?: boolean
  }
</script>

<script lang="ts">
  interface Props {
    items: MenuItem[]
    /** Where the mouse was. */
    x: number
    y: number
    label: string
    onclose: () => void
  }
  let { items, x, y, label, onclose }: Props = $props()

  function open(menu: HTMLElement) {
    menu.showPopover()
    const { width, height } = menu.getBoundingClientRect()
    const rtl = document.documentElement.dir === 'rtl'
    const left = rtl ? x - width : x
    menu.style.left = `${Math.max(8, Math.min(left, innerWidth - width - 8))}px`
    menu.style.top = `${Math.max(8, Math.min(y, innerHeight - height - 8))}px`
    menu.querySelector('button')?.focus()
  }

  function onkeydown(event: KeyboardEvent & { currentTarget: HTMLElement }) {
    const buttons = [...event.currentTarget.querySelectorAll('button')]
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement)
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: -1 }[event.key]
    if (to === undefined) return
    event.preventDefault()
    event.stopPropagation()
    buttons.at(to % buttons.length)?.focus()
  }
</script>

<div
  {@attach open}
  popover="auto"
  role="menu"
  tabindex="-1"
  aria-label={label}
  {onkeydown}
  ontoggle={(e) => e.newState === 'closed' && onclose()}
  class="fixed inset-auto m-0 min-w-48 rounded-xl border border-line bg-raised p-1 text-text shadow-float open:animate-[fade_100ms]"
>
  {#each items as item (item.label)}
    {#if item.apart}<hr class="mx-2 my-1 border-line" />{/if}
    <button
      type="button"
      role="menuitem"
      class="flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-start hover:bg-hover focus-visible:bg-hover focus-visible:outline-none {item.danger
        ? 'text-bad'
        : ''}"
      onclick={(e) => {
        e.currentTarget.closest<HTMLElement>('[popover]')?.hidePopover()
        item.run()
      }}
    >
      <item.icon size={16} />
      {item.label}
    </button>
  {/each}
</div>
