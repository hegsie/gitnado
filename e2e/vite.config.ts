import path from 'path';
import { fileURLToPath } from 'url';
import { defineConfig, mergeConfig, type Plugin } from 'vite';
import appConfig from '../vite.config';

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

// Keeps import.meta.env.DEV true, which exposes the stores the fixtures drive.
process.env.NODE_ENV = 'development';

/**
 * Source modules that specs import by their dev-server URL
 * (`import('/src/….ts')`). A bundle has no such URLs, so each is emitted as an
 * extra entry; it shares module instances with the app, exactly as it does on
 * the dev server. A spec importing a module missing from here fails to fetch it.
 */
const specModules = [
  'src/components/panels/gn-output-panel',
  'src/components/sidebar/gn-gitflow-panel',
  'src/services/tauri-api',
];

/** Serves the `.ts` URLs above from the `.js` entries emitted for them. */
const serveSpecModules: Plugin = {
  name: 'e2e-spec-modules',
  configurePreviewServer(server) {
    server.middlewares.use((req, _res, next) => {
      const module = specModules.find((name) => req.url === `/${name}.ts`);
      if (module) req.url = `/${module}.js`;
      next();
    });
  },
};

/**
 * CI serves the app to Playwright as one development-mode bundle. The dev
 * server makes every page load fetch the module graph file by file, which cost
 * about half of the suite's running time.
 */
export default mergeConfig(
  appConfig,
  defineConfig({
    root: rootDir,
    mode: 'development',
    plugins: [serveSpecModules],
    build: {
      outDir: 'e2e/dist',
      minify: false,
      rolldownOptions: {
        preserveEntrySignatures: 'exports-only',
        input: {
          index: path.join(rootDir, 'index.html'),
          ...Object.fromEntries(
            specModules.map((name) => [name, path.join(rootDir, `${name}.ts`)])
          ),
        },
        output: {
          entryFileNames: (chunk) =>
            specModules.includes(chunk.name) ? '[name].js' : 'assets/[name]-[hash].js',
        },
      },
    },
    preview: { port: 1420, strictPort: true },
  })
);
