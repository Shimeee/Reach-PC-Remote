// Some encoders do not say that their pictures come in the order they are shown.
// The decoder then holds several back to be sure, and the phone seems to lag. This
// adds the missing words to the stream's description (H.264, 7.3.2.1.1 and E.1.1).

class Bits {
  constructor(bytes) { this.b = bytes; this.at = 0; }
  one() { const v = this.b[this.at >> 3] >> (7 - (this.at & 7)) & 1; if (this.at >> 3 >= this.b.length) throw Error('end'); this.at++; return v; }
  skip(n) { while (n-- > 0) this.one(); }
  ue() { let n = 0; while (!this.one()) if (++n > 31) throw Error('number'); let v = 1; while (n--) v = v * 2 + this.one(); return v - 1; }
}

/** Takes and returns one parameter set, without its start code. */
function inOrder(sps) {
  try {
    // A 3 after two zeros only keeps the data from looking like a start code.
    const raw = sps.filter((v, i) => !(v === 3 && i > 2 && !sps[i - 1] && !sps[i - 2]));
    const r = new Bits(raw);
    r.skip(8);
    let profile = 0;
    for (let i = 0; i < 8; i++) profile = profile * 2 + r.one();
    r.skip(16);
    r.ue();
    if ([100, 110, 122, 244, 44, 83, 86, 118, 128].includes(profile)) {
      if (r.ue() === 3) r.one();
      r.ue(); r.ue(); r.one();
      if (r.one()) return sps;
    }
    r.ue();
    const order = r.ue();
    if (order === 0) r.ue();
    else if (order === 1) { r.one(); r.ue(); r.ue(); for (let n = r.ue(); n > 0; n--) r.ue(); }
    const frames = r.ue();
    r.one(); r.ue(); r.ue();
    if (!r.one()) r.one();
    r.one();
    if (r.one()) { r.ue(); r.ue(); r.ue(); r.ue(); }
    const out = [];
    const copy = to => { for (let i = out.length; i < to; i++) out.push(raw[i >> 3] >> (7 - (i & 7)) & 1); };
    const put = v => { const s = (v + 1).toString(2); for (let i = 1; i < s.length; i++) out.push(0); for (const c of s) out.push(+c); };
    if (r.one()) {
      if (r.one()) { let kind = 0; for (let i = 0; i < 8; i++) kind = kind * 2 + r.one(); if (kind === 255) r.skip(32); }
      if (r.one()) r.one();
      if (r.one()) { r.skip(4); if (r.one()) r.skip(24); }
      if (r.one()) { r.ue(); r.ue(); }
      if (r.one()) r.skip(65);
      const buffer = () => { if (!r.one()) return 0; const n = r.ue() + 1; r.skip(8); for (let i = 0; i < n; i++) { r.ue(); r.ue(); r.one(); } r.skip(20); return 1; };
      if (buffer() + buffer()) r.one();
      r.one();
      copy(r.at);
    } else {
      copy(r.at - 1);
      out.push(1, 0, 0, 0, 0, 0, 0, 0, 0);
    }
    // Restrictions: yes; no picture is shown later than it came.
    out.push(1, 1);
    put(0); put(0); put(15); put(15); put(0); put(Math.max(1, frames));
    out.push(1);
    while (out.length % 8) out.push(0);
    const made = [];
    for (let i = 0; i < out.length; i += 8) {
      const v = parseInt(out.slice(i, i + 8).join(''), 2), n = made.length;
      if (v <= 3 && n > 1 && !made[n - 1] && !made[n - 2]) made.push(3);
      made.push(v);
    }
    return Uint8Array.from(made);
  } catch { return sps; }
}

/** Where the parameter set is in a picture, or null. */
function findSps(h264) {
  const starts = i => h264[i] === 0 && h264[i + 1] === 0 && h264[i + 2] === 1;
  for (let i = 0; i + 4 < h264.length; i++) {
    if (!starts(i) || (h264[i + 3] & 31) !== 7) continue;
    let end = i + 4;
    while (end < h264.length && !starts(end)) end++;
    while (end < h264.length && h264[end - 1] === 0) end--;
    return [i + 3, end];
  }
  return null;
}
