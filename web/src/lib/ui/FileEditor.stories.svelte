<script module lang="ts">
  import preview from '../../../.storybook/preview'
  import FileEditor from '@artifacts/editor'
  const { Story } = preview.meta({ title: 'UI/File editor', component: FileEditor })
</script>

<Story name="Markdown" args={{ path: 'post.md', value: '# First post\n\nA **Markdown** draft.' }} />
<Story name="Preview" args={{ path: 'post.md', readonly: true, value: '# First post\n\n[Heading](#first-post)\n\n<script>alert(1)</script>' }} />
<Story name="YAML" args={{ path: 'settings.yaml', value: 'title: Blog\npublished: true' }} />
<Story name="JSON" args={{ path: 'post.json', value: '{\n  "title": "Blog"\n}' }} />
<Story name="JavaScript" args={{ path: 'main.js', value: 'export const title = "Blog"' }} />
<Story name="TypeScript" args={{ path: 'main.ts', value: 'export const title: string = "Blog"' }} />
<Story name="SVG" args={{ path: 'icon.svg', value: '<svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="8"/></svg>' }} />
<Story name="CSS" args={{ path: 'theme.css', value: 'body { color: #b4a6ff; }' }} />
<Story name="HTML" args={{ path: 'index.html', value: '<article><h1>Blog</h1></article>' }} />
<Story name="Plain text" args={{ path: 'notes.txt', value: 'Notes' }} />
