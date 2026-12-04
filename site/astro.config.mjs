// @ts-check
import { defineConfig } from "astro/config";

// The canonical site is razdor.indicozy.dev; the GitHub Pages copy is built with
// RAZDOR_SITE_BASE=/razdor/ (every internal link goes through import.meta.env.BASE_URL).
// public/site-kind.txt marks this as the Astro site: it ships to the owner's VPS only (tools/site/site_target.py
// checks it; the old HTML site on gh-pages goes to GitHub Pages only).
export default defineConfig({
  site: "https://razdor.indicozy.dev",
  base: process.env.RAZDOR_SITE_BASE ?? "/",
  trailingSlash: "always",
  build: { format: "directory" },
});
