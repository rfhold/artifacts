<script lang="ts">
  import { Files } from '@lucide/svelte'
  let { title, description, icon: Glyph = Files }: { title: string; description: string; icon?: typeof Files } = $props()
</script>

<section>
  <div><Glyph size={28} strokeWidth={1.6} aria-hidden="true" /></div>
  <h2>{title}</h2>
  <p>{description}</p>
</section>

<style>
  section { padding: 75px 22px; text-align: center }
  div {
    display: grid;
    place-items: center;
    width: 58px;
    height: 58px;
    border-radius: 16px;
    margin: 0 auto 20px;
    color: var(--accent);
    background: var(--tint);
    box-shadow: -6px 5px 0 -1px var(--surface), -6px 5px 0 var(--border);
    transform: rotate(5deg);
  }
  p { margin-top: 6px }
</style>
