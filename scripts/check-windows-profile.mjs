import { chromium } from '@playwright/test';
import { build } from 'vite';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [mode] = process.argv.slice(2);
const [bundle] = await build({
  configFile: false, logLevel: 'error', publicDir: false,
  build: { write: false, lib: {
    entry: fileURLToPath(new URL('./windows-profile.ts', import.meta.url)),
    name: 'BridgeFixture', formats: ['iife']
  } }
});
if (mode === 'build') process.exit(0);
if (!['seed', 'verify'].includes(mode) || process.env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
    process.env.GITHUB_REPOSITORY !== 'Nuklez16/invid-desktop-app' || process.platform !== 'win32') {
  throw Error('Expected disposable Windows runner');
}
const digestFile = join(process.env.RUNNER_TEMP, 'bridge-fixture', 'profile.digest');
let browser;
for (let attempt = 0; attempt < 30; attempt++) {
  try {
    const host = attempt % 2 ? '[::1]' : '127.0.0.1';
    browser = await chromium.connectOverCDP(`http://${host}:${Number(process.env.INVID_TEST_PORT)}`, { timeout: 3000 });
    break;
  } catch (err) {
    if (attempt === 29) throw err;
    await new Promise(resolve => setTimeout(resolve, 500));
  }
}
try {
  const pages = browser.contexts().flatMap(context => context.pages())
    .filter(page => {
      const { hostname, pathname } = new URL(page.url());
      return hostname === 'tauri.localhost' && ['/', '/index.html'].includes(pathname);
    });
  if (pages.length !== 1) throw Error('Expected one installed Invid window');
  const digest = await pages[0].evaluate(bundle.output[0].code + '\nBridgeFixture.check(' + (mode === 'seed') + ')');
  if (typeof digest !== 'string' || digest.split('-').length !== 32) throw Error('Invalid digest');
  if (mode === 'seed') writeFileSync(digestFile, digest, {flag: 'wx'});
  else if (readFileSync(digestFile, 'utf8') !== digest) throw Error('Protected profile changed');
  console.log('Verified protected device signature, archive epoch, pins, preferences and bookmark in ' + mode);
} finally {
  await browser.close();
}
