<script lang="ts">
  // The Braid mark: two crossing strands, human blue and AI magenta.
</script>

<svg width="22" height="16" viewBox="0 0 22 16" aria-hidden="true">
  <path d="M1 8 C6 0, 10 16, 15 8 S 21 2, 21 2" class="human" />
  <path d="M1 8 C6 16, 10 0, 15 8 S 21 14, 21 14" class="ai" />
</svg>

<style>
  svg {
    flex: none;
    display: block;
  }
  path {
    fill: none;
    stroke-width: 2;
    stroke-linecap: round;
  }
  .human {
    stroke: var(--human);
  }
  .ai {
    stroke: var(--ai);
  }
</style>
