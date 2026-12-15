<script lang="ts">
  let { size = 18 }: { size?: number } = $props()
  // Gradients are found by their names, which must not repeat in a page.
  const id = $props.id()
</script>

<!-- The same shapes as in src-tauri/icons/icon.svg, without its margin. -->
<svg viewBox="64 64 896 896" width={size} height={size} aria-hidden="true">
  <defs>
    <linearGradient id="{id}-leg" gradientUnits="userSpaceOnUse" x1="0" y1="280" x2="0" y2="856">
      <stop offset="0" stop-color="#0023cd" />
      <stop offset=".36" stop-color="#0042e7" />
      <stop offset="1" stop-color="#0068ff" />
    </linearGradient>
    <linearGradient id="{id}-band" gradientUnits="userSpaceOnUse" x1="110" y1="150" x2="539" y2="730">
      <stop offset="0" stop-color="#00a1ff" />
      <stop offset=".52" stop-color="#006cff" />
      <stop offset="1" stop-color="#0037df" />
    </linearGradient>
    <linearGradient id="{id}-arrow" gradientUnits="userSpaceOnUse" x1="0" y1="88" x2="0" y2="936">
      <stop offset="0" stop-color="#05bdfa" />
      <stop offset=".6" stop-color="#0ee3f6" />
      <stop offset="1" stop-color="#03ebf1" />
    </linearGradient>
  </defs>
  <path
    fill="url(#{id}-leg)"
    d="M64 280C64 245 85 215 120 215C152 215 172 237 182 249.5L304 398V820Q304 856 268 856H100Q64 856 64 820Z"
  />
  <path
    fill="url(#{id}-band)"
    d="M64 280V212A124 124 0 0 1 188 88H312Q352 88 378 120L624 420V672H528L182 249.5C172 237 152 215 120 215C85 215 64 245 64 280Z"
  />
  <path
    fill="url(#{id}-arrow)"
    d="M624 672V132Q624 88 668 88H820Q864 88 864 132V672H960L744 936L528 672Z"
  />
</svg>
