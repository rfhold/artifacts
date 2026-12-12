<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import Button from './Button.svelte'

  const { Story } = preview.meta({ title: 'UI/Button', component: Button })
</script>

<Story name="Primary" args={{ label: 'Save draft' }} />
<Story name="Secondary" args={{ label: 'Cancel', variant: 'secondary' }} />
<Story name="Danger" args={{ label: 'Delete', variant: 'danger' }} />
<Story name="Disabled" args={{ label: 'Save draft', disabled: true }} />
