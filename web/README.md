# Uncede website

Run these commands from `web/` with Node.js 22.12 or newer and pnpm. The site needs no accounts, API keys or running Grist server.

```sh
pnpm install --frozen-lockfile
pnpm dev
```

Run `pnpm build` to type-check the site and build static files in `dist/`. Serve that directory over HTTP or HTTPS. The build uses relative paths so it can live under a project subdirectory.

## Updating the paper

The article and its four tables are in `index.html`. The original [PDF](public/uncede_paper.pdf) is included alongside the web edition. The site adds navigation, a selectable architecture diagram, the five controls from Table 2 and the paired timing measurements from Figure 2. The web figure captions describe these interactive versions.

Keep the controls in `src/ControlFigure.tsx` consistent with Table 2. The measurements in `src/timingPairs.ts` are milliseconds from the paper's two five-pair comparisons. Changing storage or metric recomputes the medians. Check all four against Table 3 when updating the data.

The examples simulate the repository's [Customers and Tasks fixture](../crates/capture/tests/fixtures/customers-tasks/capture.json). They run entirely in the browser. The article distinguishes the local release12 evaluation from the earlier optimization trials. The site contains no underlying workspace captures.
