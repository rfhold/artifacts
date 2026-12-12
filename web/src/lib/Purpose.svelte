<script lang="ts">
  import type { Version } from './artifacts'

  let { version, alias, store }: { version?: Version; alias: string; store: boolean } = $props()
  let access = $derived(version?.access)
</script>

<input type="hidden" name="accessAlias" value={alias} />
<label>Purpose of {alias || 'this binding'}
  <textarea name="purpose" required rows="2" maxlength={1024}
    placeholder="Explain why the app needs this access"
    value={access?.purposes && Object.hasOwn(access.purposes, alias) ? access.purposes[alias] : ''}></textarea>
</label>
{#if store}
  <label><input type="checkbox" name="publicAccess" value={alias} checked={access?.publicAccess?.includes(alias)} />
    Allow anonymous visitors to use this alias within the store’s public grants
  </label>
{/if}

<style>
  textarea { display: block; width: 100%; padding: 9px; margin-top: 6px; background: var(--surface); color: var(--ink); border: 1px solid var(--border); border-radius: var(--radius); font: inherit; resize: vertical }
</style>
