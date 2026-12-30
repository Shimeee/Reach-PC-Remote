// Collects the licenses of everything that ends up in the programs.
// Run: node tools/notices.mjs > THIRD-PARTY-NOTICES.txt
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const cargo = (...a) => execFileSync('cargo', a, { encoding: 'utf8', maxBuffer: 1 << 28 });
const target = 'x86_64-pc-windows-msvc';
const used = new Set(cargo('tree', '-e', 'normal', '--target', target, '--prefix', 'none', '-f', '{p}').split('\n').map(l => l.split(' ').slice(0, 2).join(' ')));
const packages = JSON.parse(cargo('metadata', '--format-version', '1', '--filter-platform', target)).packages
  .filter(p => p.source && used.has(`${p.name} v${p.version}`));

const texts = new Map(), bare = [];
for (const p of packages) {
  const dir = dirname(p.manifest_path), who = `${p.name} ${p.version} (${p.license})`;
  const files = readdirSync(dir, { withFileTypes: true }).filter(f => f.isFile() && /^(licen[sc]e|copying|copyright|notice|unlicense)/i.test(f.name));
  if (!files.length) bare.push(`${who} ${p.repository ?? ''}`);
  for (const f of files) {
    const t = readFileSync(join(dir, f.name), 'utf8').replace(/\r\n/g, '\n').trim();
    texts.set(t, [...(texts.get(t) ?? []), who]);
  }
}
texts.set(readFileSync(join(import.meta.dirname, '../ui/alexandria-license.txt'), 'utf8').replace(/\r\n/g, '\n').trim(), ['Alexandria, the font (OFL-1.1)']);
const line = '='.repeat(78);
console.log(`Reach contains software written by others. Their licenses follow.

Parts under the Mozilla Public License 2.0 are used unchanged; their source code
is at https://crates.io/crates/ followed by the name.

The Android app also contains, under the Apache License 2.0 (its text is below):
AndroidX and Jetpack Compose (The Android Open Source Project), Kotlin and
kotlinx.coroutines (JetBrains), ZXing (ZXing authors), ZXing Android Embedded
(ZXing authors, Journey Mobile), Java Native Access (Timothy Wall and others) and
iroh (n0, inc.), which is built from many of the Rust packages listed here.

Packages without a license file of their own:
${bare.map(b => '  ' + b).join('\n')}`);
for (const [t, who] of [...texts].sort((a, b) => b[1].length - a[1].length)) console.log(`\n${line}\n${[...new Set(who)].join('\n')}\n${line}\n\n${t}`);
