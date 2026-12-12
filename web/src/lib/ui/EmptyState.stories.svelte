<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import EmptyState from './EmptyState.svelte'

  const { Story } = preview.meta({ title: 'UI/Empty state', component: EmptyState })
</script>

<Story name="Drafts" args={{ title: 'No drafts yet', description: 'Create an artifact to get started.' }} />
