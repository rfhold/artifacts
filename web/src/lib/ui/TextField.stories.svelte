<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import TextField from './TextField.svelte'

  const { Story } = preview.meta({ title: 'UI/Text field', component: TextField })
</script>

<Story name="Default" args={{ label: 'Title', placeholder: 'MCP inspector' }} />
<Story name="Hint" args={{ label: 'Shell', hint: 'Enter a shell ID.' }} />
<Story name="Invalid" args={{ label: 'Title', error: 'Enter a title.' }} />
