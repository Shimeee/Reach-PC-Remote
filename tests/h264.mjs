// The words added to a stream's description must not change anything else in it.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import assert from 'node:assert/strict';
const { inOrder, findSps, Bits } = new Function(readFileSync(join(import.meta.dirname, '../ui/h264.js'), 'utf8') + '; return { inOrder, findSps, Bits };')();

const bits = s => { while (s.length % 8) s += '0'; return Uint8Array.from(s.match(/.{8}/g), b => parseInt(b, 2)); };
const ue = v => { const b = (v + 1).toString(2); return '0'.repeat(b.length - 1) + b; };
// Baseline, 480x1056, without and with a description of its colors.
const head = '01100111' + '01000010' + '11000000' + '00011111' + ue(0) + ue(4) + ue(2) + ue(1) + '0' + ue(29) + ue(65) + '1' + '1' + '0';
const bare = bits(head + '0' + '1'), full = bits(head + '1' + '0' + '0' + '1' + '101' + '0' + '1' + '000000010000000100000001' + '0' + '0' + '0' + '0' + '0' + '0' + '1');
for (const sps of [bare, full]) {
  const r = inOrder(sps), all = [...r.filter((v, i) => !(v === 3 && i > 2 && !r[i - 1] && !r[i - 2]))].map(b => b.toString(2).padStart(8, '0')).join('');
  assert.ok(all.startsWith(head + '1'));
  const tail = '1' + '1' + ue(0) + ue(0) + ue(15) + ue(15) + ue(0) + ue(1) + '1';
  assert.ok(all.replace(/0*$/, '').endsWith(tail), 'says that no picture waits');
  assert.deepEqual(inOrder(r), r, 'a second time changes nothing');
  assert.ok(![...r.keys()].some(i => !r[i] && !r[i + 1] && r[i + 2] <= 2 && i + 2 < r.length), 'no start code inside');
}
assert.deepEqual(inOrder(Uint8Array.of(0x67, 0x42)), Uint8Array.of(0x67, 0x42));
const stream = Uint8Array.of(0, 0, 0, 1, ...bare, 0, 0, 0, 1, 0x68, 1, 2, 0, 0, 1, 0x65, 9);
assert.deepEqual(stream.subarray(...findSps(stream)), bare);
assert.equal(findSps(Uint8Array.of(0, 0, 1, 0x65, 1, 2, 3)), null);
console.log('all passed');
