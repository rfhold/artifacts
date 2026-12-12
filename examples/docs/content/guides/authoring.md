# Write a guide

Start with a Markdown file such as `guides/quickstart.md`. The path determines where the page appears in the file tree.

## Link to another file

Use paths relative to the current document:

```markdown
[Home](../README.md)
[Site settings](../reference/site.json)
```

Try the links: [Home](../README.md) or [Site settings](../reference/site.json).

## Where changes go

The object store holds your files. Each save updates a file without a new build of the Docs app.
