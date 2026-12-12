<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import ItemTree from './ItemTree.svelte'
  import { fn } from 'storybook/test'

  const { Story } = preview.meta({
    title: 'Stores/Tree',
    component: ItemTree,
    args: { select: fn() },
  })
</script>

<Story name="Files" args={{
  objects: true,
  selected: 'blog/posts/first.md',
  items: ['blog/posts/first.md', 'blog/posts/second.md', 'blog/index.html'].map(path => ({ path, data: '' })),
}} />
<Story name="Collections" args={{
  objects: false,
  items: ['posts/first', 'posts/second', 'authors/alex'].map(path => ({ path, data: '{}' })),
}} />
