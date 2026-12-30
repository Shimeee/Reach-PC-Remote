const { invoke } = window.__TAURI__.core;
const $ = id => document.getElementById(id);
let last = {}, busy = false;

function paint(s) {
  last = s;
  const pairing = s.state === 'on' && s.pairing;
  $('none').hidden = s.state !== 'none';
  $('off').hidden = s.state !== 'off';
  $('pairing').hidden = !pairing;
  $('on').hidden = s.state !== 'on' || !!pairing;
  $('name').textContent = s.pc?.name ?? 'Reach';
  const here = (s.phones ?? []).filter(p => p.connected).length;
  $('state').className = s.state;
  $('state').textContent = { none: 'Not set up yet', off: 'Not running' }[s.state]
    ?? (here ? `${here} phone${here > 1 ? 's' : ''} connected` : 'Ready');
  $('outdated').hidden = !s.outdated;

  if (pairing) {
    const { size, path } = pairing.qr;
    const key = String(path.length) + path.slice(0, 200) + path.slice(-200);
    if ($('qr').dataset.key !== key) {
      $('qr').dataset.key = key;
      $('qr').setAttribute('viewBox', `-4 -4 ${size + 8} ${size + 8}`);
      const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
      p.setAttribute('d', path);
      $('qr').replaceChildren(p);
    }
    const t = pairing.seconds;
    $('left').textContent = `${Math.floor(t / 60)}:${String(t % 60).padStart(2, '0')}`;
  }

  const sig = JSON.stringify(s.phones ?? []);
  if ($('phones').dataset.sig !== sig) {
    $('phones').dataset.sig = sig;
    $('phones').replaceChildren(...(s.phones ?? []).map(row));
  }
  $('empty').hidden = !!s.phones?.length;

  // Not there in an older service that waits for its update.
  $('far').hidden = !s.far;
  $('farswitch').setAttribute('aria-checked', String(!!s.far?.on));
  const later = (s.phones ?? []).filter(p => !p.far).map(p => p.name);
  $('fartext').textContent = !s.far?.on
    ? 'Off. Phones connect on your home network only. When this is on, a connection that finds no direct way passes through public relay servers of the iroh project, which cannot read it.'
    : !s.far.ready ? 'Connecting to the internet…'
    : later.length ? `On. Connect once at home to finish: ${later.join(', ')}.`
    : 'On. This PC must be on and awake.';
}

function row(p) {
  const li = document.createElement('li');
  li.className = p.connected ? 'connected' : '';
  const box = document.createElement('div');
  const name = document.createElement('b');
  name.textContent = p.name;
  name.dir = 'auto';
  const state = document.createElement('span');
  state.textContent = !p.connected ? 'Not connected'
    : { direct: 'Connected from outside', relay: 'Connected from outside, through a relay' }[p.way] ?? 'Connected now';
  box.append(name, state);
  const b = document.createElement('button');
  b.textContent = 'Remove';
  let sure = false;
  b.onclick = () => {
    if (!sure) {
      sure = true;
      b.textContent = 'Remove?';
      setTimeout(() => { sure = false; b.textContent = 'Remove'; }, 3000);
      return;
    }
    act(() => invoke('remove', { id: p.id }));
  };
  li.append(box, b);
  return li;
}

async function act(f) {
  if (busy) return;
  busy = true;
  $('error').textContent = '';
  document.querySelectorAll('button').forEach(b => (b.disabled = true));
  try { await f(); } catch (e) { $('error').textContent = String(e); }
  document.querySelectorAll('button').forEach(b => (b.disabled = false));
  busy = false;
  await refresh();
}

document.addEventListener('click', e => {
  const what = e.target.dataset?.do;
  if (what === 'setup' || what === 'pair') act(() => invoke(what));
  if (what === 'far') act(() => invoke('far', { on: !last.far.on }));
  if (what === 'copy') navigator.clipboard.writeText(last.pairing.code)
    .then(() => { e.target.textContent = 'Copied'; setTimeout(() => (e.target.textContent = 'Copy the code as text'), 2000); });
});

async function refresh() {
  try { paint(await invoke('status')); } catch (e) { $('error').textContent = String(e); }
}
refresh();
setInterval(() => { if (!document.hidden && !busy) refresh(); }, 1000);
