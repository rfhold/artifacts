import { definePreview } from '@storybook/svelte-vite'
import '../src/lib/ui/theme.css'

export default definePreview({
  addons: [],
  parameters: {
    controls: {
      matchers: {
       color: /(background|color)$/i,
       date: /Date$/i,
      },
    },
  },
});
