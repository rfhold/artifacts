<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import { fn } from 'storybook/test'
  import SchemaEditor from './SchemaEditor.svelte'
  import Records from './Records.svelte'
  import type { Schema } from './schema'
  import type { Store } from './storage'
  import './relational.css'

  const schema: Schema = {
    collections: [
      {
        name: 'posts', indexedFields: ['title'],
        schema: {
          type: 'object', required: ['title'], additionalProperties: false,
          properties: { title: { type: 'string' }, published: { type: 'boolean' }, views: { type: 'integer' }, authorId: { type: 'string' } },
        },
      },
      {
        name: 'authors', indexedFields: [],
        schema: { type: 'object', properties: { name: { type: 'string' } } },
      },
    ],
    relationships: [{
      name: 'author', fromCollection: 'posts', fromField: 'authorId', toCollection: 'authors',
      cardinality: 'many-to-one', inverse: 'posts',
    }],
  }
  const store: Store = {
    id: 'blog', name: 'Blog', revision: 1, kind: 'relational', schema,
    items: [
      { path: 'posts/first', data: '{"title":"First post","published":true,"views":120,"authorId":"alex"}' },
      { path: 'posts/second', data: '{"title":"Next up","published":false,"views":0}' },
      { path: 'authors/alex', data: '{"name":"Alex"}' },
    ],
  }
  const { Story } = preview.meta({ title: 'Stores/Relational', parameters: { layout: 'padded' } })
  const save = fn()
  const cancel = fn()
  const open = fn()
</script>

<Story name="Table">
  <Records {store} {schema} collection={schema.collections[0]} {save} {open} busy={false} dirty={false} />
</Story>
<Story name="Inverse">
  <Records {store} {schema} collection={schema.collections[1]} selected={store.items[2]} {save} {open} busy={false} dirty={false} />
</Story>
<Story name="Schema">
  <SchemaEditor {store} {schema} {save} {cancel} busy={false} dirty={false} />
</Story>
