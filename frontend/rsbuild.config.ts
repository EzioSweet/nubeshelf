import { defineConfig } from "@rsbuild/core";
import { pluginBabel } from "@rsbuild/plugin-babel";
import { pluginSass } from "@rsbuild/plugin-sass";
import { pluginSolid } from "@rsbuild/plugin-solid";

export default defineConfig({
  plugins: [
    // The Solid plugin compiles JSX through Babel, so it needs the Babel plugin registered first
    // and told to handle the TS/JSX sources (@rsbuild/plugin-solid README, "Solid 1").
    pluginBabel({ include: /\.(?:jsx|tsx)$/ }),
    pluginSolid(),
    pluginSass(),
  ],
  source: {
    entry: { index: "./src/index.tsx" },
  },
  html: {
    template: "./src/index.html",
  },
  output: {
    cleanDistPath: {
      enable: "auto",
      // dist/ is gitignored except for this placeholder, which keeps the folder present in a fresh
      // clone so rust-embed's compile-time folder exists before anyone has built the frontend.
      keep: [/\.gitkeep$/],
    },
  },
  server: {
    // Dev only: the shipped binary serves the API and the SPA from the same origin (spec §5).
    proxy: {
      "/api": "http://127.0.0.1:8080",
    },
  },
});
