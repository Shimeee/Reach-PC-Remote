// The Update button against a pretend release on this PC. Only downloads and checks
// the signature, installs nothing.
// Run: node tests/update.mjs   (after node tools/release.mjs and cargo build)
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { check, main, sleep } from './phone.mjs';
import { reach } from './window.mjs';

const dist = f => join(import.meta.dirname, '../dist', f);
const setup = readFileSync(dist('Reach-setup.exe')), latest = JSON.parse(readFileSync(dist('latest.json')));
let version = latest.version, mine = '0.6.0', file = setup;
const web = createServer((q, a) => {
  if (q.url !== '/latest.json') return a.end(file);
  const p = latest.platforms['windows-x86_64'];
  a.end(JSON.stringify({ ...latest, version, platforms: { 'windows-x86_64': { ...p, url: `http://127.0.0.1:${web.address().port}/setup.exe` } } }));
});

async function press() {
  const app = reach({ build: 'debug', env: { REACH_WINDOW: '1', REACH_VERSION: mine, REACH_UPDATES: `http://127.0.0.1:${web.address().port}/latest.json` } });
  try {
    const p = await app.page(20000, 'index');
    const shown = async () => p.run(`document.getElementById('update')?.hidden === false && document.getElementById('newname').textContent`);
    let name = false;
    for (let i = 0; i < 30 && !(name = await shown()); i++) await sleep(200);
    if (!name) return { name };
    await p.run(`document.querySelector('[data-do=update]').click()`);
    let said = '';
    for (let i = 0; i < 100 && !said; i++) { await sleep(200); said = await p.run(`document.getElementById('error').textContent`); }
    return { name, said, errors: p.errors };
  } finally { await app.stop(); }
}

main(async () => {
  await new Promise(r => web.listen(0, '127.0.0.1', r));
  const good = await press();
  check('a newer version shows the button', good.name === `Reach ${version} is out`);
  console.log('      ' + good.said, good.errors);
  check('our installer is accepted', good.said === `test: ${setup.length} bytes with a good signature`);
  file = Buffer.from(setup); file[file.length >> 1] ^= 1;
  const bad = await press();
  check('a changed installer is refused', /signature/i.test(bad.said) && !/good/.test(bad.said));
  console.log('      ' + bad.said);
  file = setup;
  version = '99.0.0';
  const lie = await press();
  check('an old installer under a new number is refused', /signed for version/.test(lie.said));
  version = mine = latest.version;
  check('the same version shows nothing', (await press()).name === false);
  web.close();
});
