// Draws the icon (a phone with a pointer reaching out of it) and writes the
// PNG and ICO files. Run: node tools/icons.mjs
import { deflateSync, crc32 } from 'node:zlib';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = join(import.meta.dirname, '../app/icons');
const box = (x, y, x0, y0, x1, y1, r) => {
  const dx = Math.max(x0 + r - x, 0, x - (x1 - r)), dy = Math.max(y0 + r - y, 0, y - (y1 - r));
  return x >= x0 && x <= x1 && y >= y0 && y <= y1 && dx * dx + dy * dy <= r * r;
};
const arrow = [[.46, .36], [.46, .83], [.575, .72], [.65, .885], [.735, .845], [.66, .685], [.82, .685]];
const inside = (x, y, p) => {
  let c = false;
  for (let i = 0, j = p.length - 1; i < p.length; j = i++)
    if (p[i][1] > y !== p[j][1] > y && x < (p[j][0] - p[i][0]) * (y - p[i][1]) / (p[j][1] - p[i][1]) + p[i][0]) c = !c;
  return c;
};
const near = (x, y, p, d) => p.some((a, i) => {
  const b = p[(i + 1) % p.length], vx = b[0] - a[0], vy = b[1] - a[1];
  const t = Math.max(0, Math.min(1, ((x - a[0]) * vx + (y - a[1]) * vy) / (vx * vx + vy * vy)));
  return Math.hypot(x - a[0] - t * vx, y - a[1] - t * vy) < d;
});
const at = (x, y) => {
  if (inside(x, y, arrow)) return [255, 255, 255, 255];
  if (!box(x, y, .03, .03, .97, .97, .22)) return [0, 0, 0, 0];
  const bg = [11, 110, 95, 255];
  if (near(x, y, arrow, .045)) return bg;
  if (box(x, y, .25, .13, .67, .8, .08) && !box(x, y, .315, .195, .605, .735, .03)) return [160, 236, 221, 255];
  return bg;
};
function png(n) {
  const S = 6, raw = Buffer.alloc((n * 4 + 1) * n);
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    let r = 0, g = 0, b = 0, a = 0;
    for (let i = 0; i < S * S; i++) {
      const c = at((x + (i % S + .5) / S) / n, (y + (Math.floor(i / S) + .5) / S) / n);
      r += c[0] * c[3]; g += c[1] * c[3]; b += c[2] * c[3]; a += c[3];
    }
    const o = y * (n * 4 + 1) + 1 + x * 4;
    if (a) { raw[o] = r / a; raw[o + 1] = g / a; raw[o + 2] = b / a; raw[o + 3] = a / (S * S); }
  }
  const chunk = (t, d) => {
    const out = Buffer.alloc(12 + d.length);
    out.writeUInt32BE(d.length); out.write(t, 4); d.copy(out, 8);
    out.writeUInt32BE(crc32(out.subarray(4, 8 + d.length)), 8 + d.length);
    return out;
  };
  const h = Buffer.alloc(13); h.writeUInt32BE(n); h.writeUInt32BE(n, 4); h[8] = 8; h[9] = 6;
  return Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), chunk('IHDR', h), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}
writeFileSync(join(dir, '32x32.png'), png(32));
writeFileSync(join(dir, '128x128.png'), png(128));
const sizes = [16, 24, 32, 48, 256], imgs = sizes.map(png);
const head = Buffer.alloc(6 + 16 * sizes.length);
head.writeUInt16LE(1, 2); head.writeUInt16LE(sizes.length, 4);
let off = head.length;
imgs.forEach((im, i) => {
  const o = 6 + i * 16;
  head[o] = head[o + 1] = sizes[i] % 256;
  head.writeUInt16LE(1, o + 4); head.writeUInt16LE(32, o + 6);
  head.writeUInt32LE(im.length, o + 8); head.writeUInt32LE(off, o + 12);
  off += im.length;
});
writeFileSync(join(dir, 'icon.ico'), Buffer.concat([head, ...imgs]));
