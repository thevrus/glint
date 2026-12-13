// @ts-check
import { defineConfig } from 'astro/config';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  site: 'https://thevrus.github.io',
  base: '/glint',
  vite: { plugins: [tailwindcss()] },
});
