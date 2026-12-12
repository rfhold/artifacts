<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import ItemEditor from './ItemEditor.svelte'
  import { fn } from 'storybook/test'

  const { Story } = preview.meta({
    title: 'Stores/Editor',
    component: ItemEditor,
    args: { save: fn(), remove: fn(), busy: false, dirty: false },
  })
</script>

<Story name="Text file" args={{
  items: [],
  item: { path: 'blog/first.md', data: '# First post' },
}} />
