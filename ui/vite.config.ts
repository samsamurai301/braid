import { fileURLToPath } from 'node:url';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vitest/config';

const repoRoot = fileURLToPath(new URL('..', import.meta.url));

export default defineConfig({
  // braidd serves the build at /app/.
  base: '/app/',
  plugins: [svelte()],
  server: {
    port: 5173,
    strictPort: true,
    // components.css lives in docs/design/.
    fs: { allow: [repoRoot] },
    // Run `braidd --dev` so the daemon accepts this origin.
    proxy: {
      '/v1': { target: 'http://127.0.0.1:7471', changeOrigin: true, ws: true },
    },
  },
  build: {
    target: 'es2022',
    assetsInlineLimit: 0,
    reportCompressedSize: true,
  },
  test: {
    include: ['tests/**/*.test.ts'],
    environment: 'node',
  },
});
