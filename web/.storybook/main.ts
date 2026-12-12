import { defineMain } from '@storybook/svelte-vite/node';

export default defineMain({
  "stories": [
    "../src/**/*.stories.@(js|ts|svelte)"
  ],
  "addons": [],
  "framework": "@storybook/svelte-vite"
});