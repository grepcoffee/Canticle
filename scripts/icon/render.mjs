// Rasterize SVGs to PNGs with headless Chromium (Playwright), used by scripts/build-icon.sh
// when rsvg-convert is not installed.
// Usage: node render.mjs <in.svg> <size> <out.png> [<in.svg> <size> <out.png> ...]
// Playwright is resolved from $PLAYWRIGHT_DIR (a folder with node_modules/playwright).
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';
import path from 'node:path';

const dir = process.env.PLAYWRIGHT_DIR;
if (!dir) throw new Error('set PLAYWRIGHT_DIR to a folder containing node_modules/playwright');
const { chromium } = createRequire(path.join(path.resolve(dir), 'package.json'))('playwright');

const args = process.argv.slice(2);
if (args.length === 0 || args.length % 3 !== 0) throw new Error('expected <in.svg> <size> <out.png> triples');
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1200, height: 1200 }, deviceScaleFactor: 1 });
for (let i = 0; i < args.length; i += 3) {
  const [svg, sizeText, out] = args.slice(i, i + 3);
  const size = Number(sizeText);
  const data = readFileSync(svg).toString('base64');
  await page.setContent(
    `<html><body style="margin:0;background:transparent">` +
      `<img id="i" style="display:block" width="${size}" height="${size}" src="data:image/svg+xml;base64,${data}">` +
      `</body></html>`,
  );
  await page.waitForFunction(() => document.getElementById('i').complete);
  await page.screenshot({ path: out, omitBackground: true, clip: { x: 0, y: 0, width: size, height: size } });
}
await browser.close();
