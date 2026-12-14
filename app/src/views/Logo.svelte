<script lang="ts">
  let { size = 18 }: { size?: number } = $props()
</script>

<!-- The sail of the program's icon, without its background. -->
<svg viewBox="208 208 608 608" width={size} height={size} aria-hidden="true" class="text-accent">
  <path d="M548 232C700 344 764 470 770 600H548Z" fill="currentColor" />
  <path d="M484 312C390 400 322 498 300 600H484Z" fill="currentColor" opacity=".6" />
  <path
    d="M256 664H784C760 740 690 788 606 788H434C350 788 280 740 256 664Z"
    fill="currentColor"
  />
</svg>
