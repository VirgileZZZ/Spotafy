// Barre du bas (forme d'onde), panneau « lecture en cours », paroles.

import { $, S, DESKTOP, TOUCH, api, artist, attempt, cover, esc, fire, icon, like, on, store, time, tintOf, toast } from './core.js';
import { P, dequeue, jump, length, loudness, next, now, prev, seek, set, toggle, upcoming } from './player.js';
import { mainArtist, trackMenu } from './views.js';

const bar = $('#bar'), panel = $('#now'), app = $('#app');
const ui = { open: store.get('panel', innerWidth > 1180), tab: store.get('tab', 'queue') };

bar.innerHTML = `<canvas class="wave" id="wave" role="slider" tabindex="0" aria-label="Position dans le morceau" aria-valuemin="0"></canvas>
  <div class="bar-l" id="bar-track"></div>
  <div class="bar-c">
    <button class="ib" data-do="shuffle" title="Aléatoire (S)" aria-label="Lecture aléatoire">${icon('shuffle')}</button>
    <button class="ib lg" data-do="prev" title="Précédent (Ctrl + ←)" aria-label="Précédent">${icon('prev')}</button>
    <button class="playb" data-do="toggle" title="Lecture (Espace)" aria-label="Lecture"></button>
    <button class="ib lg" data-do="next" title="Suivant (Ctrl + →)" aria-label="Suivant">${icon('skip')}</button>
    <button class="ib" data-do="repeat" title="Répéter (R)" aria-label="Répéter"></button>
  </div>
  <div class="bar-r"><span class="clock"><b id="t-now">0:00</b> / <span id="t-len">0:00</span></span>
    <button class="ib" data-do="mute" title="Couper le son (M)" aria-label="Couper le son"></button>
    <input type="range" id="vol" min="0" max="100" aria-label="Volume">
    <button class="ib" data-do="lyrics" title="Paroles (P)" aria-label="Paroles">${icon('lyrics')}</button>
    <button class="ib" data-do="panel" title="Lecture en cours (Q)" aria-label="Panneau de lecture">${icon('panel')}</button></div>`;

function drawTrack() {
  const t = P.current;
  $('#bar-track').innerHTML = t ? `<button class="art" data-do="open" aria-label="Ouvrir la lecture en cours">${cover(t)}</button>
    <span class="two"><b>${esc(t.title)}</b><small>${esc(artist(t))}</small></span>
    <button class="ib heart ${t.liked ? 'on' : ''}" data-do="like" title="Favori (L)" aria-label="Favori" aria-pressed="${!!t.liked}">${icon('heart')}</button>` : '';
  app.classList.toggle('idle', !t);
}
function drawState() {
  const s = (q, on, html) => document.querySelectorAll(`[data-do="${q}"]`).forEach(b => { b.classList.toggle('on', on); if (html && b.dataset.h !== html) { b.innerHTML = html; b.dataset.h = html; } });
  s('toggle', P.playing, icon(P.playing ? 'pause' : 'play'));
  s('shuffle', P.shuffle);
  s('repeat', P.repeat !== 'off', icon(P.repeat === 'one' ? 'repeat1' : 'repeat'));
  s('mute', false, icon(P.muted || !P.volume ? 'mute' : 'vol'));
  s('panel', ui.open);
  s('lyrics', ui.open && ui.tab === 'lyrics');
  const v = $('#vol');
  v.value = P.muted ? 0 : Math.round(P.volume * 100);
  v.style.setProperty('--v', v.value + '%');
  app.classList.toggle('playing', P.playing);
}

/* ------------------------------- forme d'onde ---------------------------- */

const waves = new Set([$('#wave')]);
let raf = 0, hover = null, lvl = 0, colors = null, fading = 0;
const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;

function drawWave(cv) {
  const w = cv.clientWidth, h = cv.clientHeight, dpr = devicePixelRatio || 1;
  if (!w || !h) return;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) { cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr); }
  const g = cv.getContext('2d');
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, h);
  if (performance.now() < fading) colors = null; // couleur en cours de transition
  colors ||= (s => ({ on: s.getPropertyValue('--tint').trim(), off: s.getPropertyValue('--wave').trim(), hov: s.getPropertyValue('--wave-hover').trim() }))(getComputedStyle(app));
  const step = 4, n = Math.floor(w / step), dur = length() || 1, at = now() / dur * w, ov = hover?.cv === cv ? hover.x : -1;
  const data = P.waveFor === P.current?.id ? P.wave : '';
  for (let i = 0; i < n; i++) {
    let v = 0.06;
    if (data) {
      // Plusieurs valeurs par barre : on garde la plus forte, les attaques restent visibles.
      const a = Math.floor(i / n * data.length), b = Math.max(a + 1, Math.floor((i + 1) / n * data.length));
      let m = 0;
      for (let k = a; k < b; k++) m = Math.max(m, data.charCodeAt(k) - 48);
      v = Math.max(0.05, m / 63);
    }
    const x = i * step, d = (x - at) / 26;
    if (lvl && d < 1.5 && d > -4) v *= 1 + lvl * 0.7 * Math.exp(-d * d);
    const bh = Math.min(h, Math.max(2, v * h * 0.8));
    g.fillStyle = x <= at ? colors.on : x <= ov ? colors.hov : colors.off;
    g.beginPath();
    g.roundRect(x, (h - bh) / 2, step - 1.5, bh, 1.2);
    g.fill();
  }
}
const drawWaves = () => waves.forEach(c => (c.isConnected ? drawWave(c) : waves.delete(c)));
function loop() {
  raf = 0;
  if (!P.playing || document.hidden) return;
  lvl = reduce ? 0 : lvl * 0.7 + loudness() * 0.3;
  drawWaves();
  raf = requestAnimationFrame(loop);
}
const kick = () => { if (P.playing) { if (!raf) raf = requestAnimationFrame(loop); } else { lvl = 0; drawWaves(); } };
document.addEventListener('visibilitychange', kick);
addEventListener('resize', drawWaves);

function bindWave(cv) {
  const at = e => { const r = cv.getBoundingClientRect(); return Math.max(0, Math.min(r.width, e.clientX - r.left)); };
  const tip = $('#wave-tip') || Object.assign(document.body.appendChild(document.createElement('div')), { id: 'wave-tip' });
  const show = e => {
    hover = { cv, x: at(e) };
    const r = cv.getBoundingClientRect();
    tip.textContent = time(hover.x / r.width * length());
    tip.style.transform = `translate(${Math.max(24, Math.min(innerWidth - 24, r.left + hover.x))}px, ${r.top - 6}px)`;
    tip.classList.add('on');
    if (!raf) drawWaves();
  };
  const hide = () => { hover = null; tip.classList.remove('on'); if (!raf) drawWaves(); };
  cv.addEventListener('pointerdown', e => { if (P.current) { cv.setPointerCapture(e.pointerId); show(e); } });
  cv.addEventListener('pointermove', e => { if (P.current) show(e); });
  cv.addEventListener('pointerup', e => { if (hover) seek(hover.x / cv.clientWidth * length()); if (e.pointerType !== 'mouse') hide(); });
  cv.addEventListener('pointerleave', hide);
  cv.addEventListener('pointercancel', hide);
  cv.addEventListener('keydown', e => {
    const d = { ArrowLeft: -5, ArrowRight: 5, PageDown: -30, PageUp: 30 }[e.key];
    if (d) { e.preventDefault(); e.stopPropagation(); seek(now() + d); }
  });
}
bindWave($('#wave'));

let second = -1;
on('time', () => {
  const s = Math.floor(now());
  if (s !== second) {
    second = s;
    document.querySelectorAll('#t-now, .p-now').forEach(e => { e.textContent = time(s); });
    document.querySelectorAll('#t-len, .p-len').forEach(e => { e.textContent = time(length()); });
    const w = $('#wave');
    w.setAttribute('aria-valuemax', Math.round(length()));
    w.setAttribute('aria-valuenow', s);
    w.setAttribute('aria-valuetext', `${time(s)} sur ${time(length())}`);
    bar.style.setProperty('--p', `${s / (length() || 1) * 100}%`);
  }
  if (!raf) drawWaves();
  syncLyrics();
});

/* --------------------------------- panneau ------------------------------- */

function togglePanel(open = !ui.open, tab) {
  ui.open = open;
  if (tab) { ui.tab = tab; store.set('tab', tab); }
  if (innerWidth > 1180) store.set('panel', open);
  app.classList.toggle('panel', open);
  drawPanel();
  drawState();
  requestAnimationFrame(drawWaves);
}

function drawPanel() {
  if (!ui.open) { panel.innerHTML = ''; return; }
  const t = P.current;
  if (!t) { panel.innerHTML = '<div class="empty"><h2>Rien en lecture</h2><p>Double-clique sur un morceau pour le lancer.</p></div>'; return; }
  panel.innerHTML = `<div class="p-top"><button class="ib" data-do="close-panel" aria-label="Fermer">${icon(TOUCH ? 'down' : 'x')}</button><span>${esc(P.source || 'Lecture en cours')}</span>
      <button class="ib" data-do="track-menu" aria-label="Plus d'actions">${icon('more')}</button></div>
    <div class="p-art">${cover(t, true)}</div>
    <div class="p-title"><span class="two"><b>${esc(t.title)}</b><small>${t.artist ? `<a href="#/artist/${encodeURIComponent(mainArtist(t))}">${esc(t.artist)}</a>` : 'Artiste inconnu'}</small></span>
      <button class="ib lg heart ${t.liked ? 'on' : ''}" data-do="like" aria-label="Favori">${icon('heart')}</button></div>
    <div class="p-ctl"><canvas class="wave" id="p-wave"></canvas><div class="p-time"><span class="p-now">${time(now())}</span><span class="p-len">${time(length())}</span></div>
      <div class="p-btns"><button class="ib" data-do="shuffle" aria-label="Aléatoire">${icon('shuffle')}</button><button class="ib lg" data-do="prev" aria-label="Précédent">${icon('prev')}</button>
      <button class="playb" data-do="toggle" aria-label="Lecture"></button><button class="ib lg" data-do="next" aria-label="Suivant">${icon('skip')}</button><button class="ib" data-do="repeat" aria-label="Répéter"></button></div></div>
    <div class="seg" role="tablist"><button role="tab" data-tab="queue" aria-selected="${ui.tab === 'queue'}">À suivre</button><button role="tab" data-tab="lyrics" aria-selected="${ui.tab === 'lyrics'}">Paroles</button></div>
    <div class="p-body" id="p-body"></div>`;
  const cv = $('#p-wave');
  waves.add(cv);
  bindWave(cv);
  drawState();
  drawTab();
}
function drawTab() { if (ui.open && P.current) ui.tab === 'lyrics' ? drawLyrics() : drawQueue(); }

function drawQueue() {
  const el = $('#p-body');
  if (!el) return;
  const u = upcoming(), li = (id, m) => {
    const t = S.byId.get(id);
    return `<div class="q" data-q="${id}" data-m="${m ? 1 : ''}"><button class="art" aria-label="Lire ${esc(t.title)}">${cover(t)}</button><span class="two"><b>${esc(t.title)}</b><small>${esc(artist(t))}</small></span>
      <button class="ib" data-do="dequeue" aria-label="Retirer de la file">${icon('x')}</button></div>`;
  };
  el.innerHTML = (u.manual.length ? `<h3>Dans la file</h3>${u.manual.map(i => li(i, true)).join('')}` : '')
    + (u.list.length ? `${u.manual.length ? '<h3>Ensuite</h3>' : ''}${u.list.map(i => li(i)).join('')}` : '')
    || '<p class="hint">Plus rien après ce morceau.</p>';
}

/* --------------------------------- paroles ------------------------------- */

let ly = { id: null, lines: null, busy: '' }, cur = -1, hold = 0;

/** Texte .lrc → [{ t, text }], décalage [offset:] compris. */
export function parseLrc(text) {
  const off = +(/^\s*\[offset:\s*([+-]?\d+)/im.exec(text)?.[1] || 0) / 1000, out = [];
  for (const l of text.split(/\r?\n/)) {
    const m = /^\s*((?:\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\]\s*)+)(.*)$/.exec(l);
    if (!m) continue;
    for (const s of m[1].matchAll(/\[(\d+):(\d+)(?:[.:](\d+))?\]/g)) {
      out.push({ t: Math.max(0, +s[1] * 60 + +s[2] + (s[3] ? +('0.' + s[3]) : 0) - off), text: m[2].replace(/<\d+:\d+(?:\.\d+)?>/g, '').trim() });
    }
  }
  return out.sort((a, b) => a.t - b.t);
}

async function drawLyrics() {
  const el = $('#p-body'), t = P.current;
  if (!el || !t) return;
  if (ly.id !== t.id) {
    ly = { id: t.id, busy: ly.busyFor === t.id ? ly.busy : '' };
    el.innerHTML = '';
    try { Object.assign(ly, await api('/api/lyrics/' + t.id)); } catch { ly.text = ''; }
    if (P.current?.id !== t.id || ui.tab !== 'lyrics' || !ui.open) return;
    ly.lines = ly.synced ? parseLrc(ly.text) : null;
  }
  const box = $('#p-body');
  if (!box) return;
  cur = -1;
  if (ly.text) {
    const note = ly.ai !== null && ly.ai !== undefined ? '<p class="hint">Paroles générées automatiquement, elles peuvent contenir des erreurs.</p>' : '';
    box.innerHTML = `<div class="ly ${ly.synced ? 'sync' : ''}">${ly.synced
      ? ly.lines.map((l, i) => `<button data-l="${i}">${esc(l.text) || '♪'}</button>`).join('')
      : ly.text.split(/\r?\n/).map(l => `<p>${esc(l) || '&nbsp;'}</p>`).join('')}</div>
      <div class="ly-foot">${note}${ly.source === 'file' ? `<button class="btn ghost" data-do="ly-delete">${icon('trash')}Supprimer ces paroles</button>` : ''}</div>`;
    syncLyrics(true);
  } else {
    box.innerHTML = `<div class="empty"><h2>Pas de paroles</h2>${ly.busy ? `<p>${esc(ly.busy)}</p>` : `
      <button class="btn main" data-ly="lrclib">${icon('search')}Chercher en ligne</button>
      ${ly.whisper ? `<button class="btn" data-ly="whisper">${icon('sound')}Transcrire l'audio</button>` : ''}
      ${ly.llm ? `<button class="btn" data-ly="llm">${icon('lyrics')}Demander au modèle local</button>` : ''}
      ${!ly.whisper && DESKTOP ? '<p class="hint">Rien en ligne ? Installe la transcription dans <a href="#/settings">Réglages</a>, rubrique Paroles.</p>' : ''}`}</div>`;
  }
}
function syncLyrics(jumpTo = false) {
  if (!ly.lines || ui.tab !== 'lyrics' || ly.id !== P.current?.id) return;
  const box = $('#p-body'), at = now() + 0.15;
  let i = -1;
  while (i + 1 < ly.lines.length && ly.lines[i + 1].t <= at) i++;
  if (i === cur && !jumpTo) return;
  const all = box?.querySelectorAll('[data-l]');
  if (!all?.length) return;
  all[cur]?.classList.remove('on');
  const far = Math.abs(i - cur) > 4;
  cur = i;
  all.forEach((b, k) => b.classList.toggle('past', k < i));
  if (i < 0) { if (jumpTo) box.scrollTop = 0; return; }
  all[i].classList.add('on');
  if (Date.now() < hold && !jumpTo) return;
  const r = all[i].getBoundingClientRect(), b = box.getBoundingClientRect();
  box.scrollTo({ top: box.scrollTop + r.top - b.top - b.height * 0.36, behavior: jumpTo || far || reduce ? 'auto' : 'smooth' });
}
for (const ev of ['wheel', 'touchmove']) panel.addEventListener(ev, () => { hold = Date.now() + 3000; }, { passive: true });

async function findLyrics(source) {
  const id = P.current.id;
  const say = m => { ly.busy = m; ly.busyFor = id; if (ly.id === id && ui.tab === 'lyrics') drawLyrics(); };
  say({ lrclib: 'Recherche…', whisper: 'Préparation…', llm: 'Le modèle réfléchit…' }[source]);
  const r = await attempt(() => api('/api/lyrics/' + id, { source }));
  if (r && !r.found) toast('Aucune parole trouvée en ligne', true);
  ly.busy = '';
  if (ly.id === id) ly.id = null;
  drawTab();
}
on('whisper', e => {
  if (e.key === ly.id && e.status === 'running') { ly.busy = `${e.step} : ${e.percent} %`; if (ui.tab === 'lyrics') drawLyrics(); }
});

/* --------------------------------- actions ------------------------------- */

export function act(name, e) {
  switch (name) {
    case 'toggle': return toggle();
    case 'next': return next();
    case 'prev': return prev();
    case 'shuffle': return set.shuffle();
    case 'repeat': return set.repeat();
    case 'mute': return set.mute();
    case 'like': return P.current && like(P.current.id);
    case 'panel': return togglePanel();
    case 'open': return togglePanel(true);
    case 'close-panel': return togglePanel(false);
    case 'lyrics': return togglePanel(!(ui.open && ui.tab === 'lyrics'), 'lyrics');
    case 'track-menu': { const r = e.target.closest('button').getBoundingClientRect(); return trackMenu(r.right - 230, r.bottom + 4, P.current.id); }
    case 'ly-delete': return attempt(() => api('/api/lyrics/' + P.current.id, undefined, 'DELETE'), 'Paroles supprimées').then(() => { ly.id = null; drawTab(); });
  }
}
bar.addEventListener('click', e => {
  const b = e.target.closest('[data-do]');
  if (b) act(b.dataset.do, e);
  else if (innerWidth <= 760 && P.current && !e.target.closest('.wave')) togglePanel(true);
});
panel.addEventListener('click', e => {
  const q = e.target.closest('.q'), b = e.target.closest('[data-do]'), l = e.target.closest('[data-l]'), f = e.target.closest('[data-ly]'), tab = e.target.closest('[data-tab]');
  if (e.target.closest('a') && innerWidth <= 1180) togglePanel(false);
  if (b?.dataset.do === 'dequeue') dequeue(q.dataset.q, q.dataset.m);
  else if (b) act(b.dataset.do, e);
  else if (tab) togglePanel(true, tab.dataset.tab);
  else if (q) jump(q.dataset.q, q.dataset.m);
  else if (l) { hold = 0; seek(ly.lines[l.dataset.l].t); } else if (f) findLyrics(f.dataset.ly);
});
$('#vol').addEventListener('input', e => set.volume(e.target.value / 100));
bar.addEventListener('wheel', e => { if (e.target.closest('.bar-r')) set.volume(P.volume - Math.sign(e.deltaY) * 0.04); }, { passive: true });

let tinted = null;
on('track', async () => {
  drawTrack();
  drawPanel();
  second = -1;
  fire('time');
  const t = P.current, k = t && t.id + t.v;
  if (k === tinted) return;
  tinted = k;
  const c = await tintOf(t);
  if (tinted !== k) return;
  c ? app.style.setProperty('--tint', c) : app.style.removeProperty('--tint');
  colors = null;
  fading = performance.now() + 750;
  drawWaves();
  if (!P.playing) setTimeout(() => { colors = null; drawWaves(); }, 760);
});
on('player', () => { drawState(); kick(); });
on('queue', () => { if (ui.tab === 'queue') drawTab(); });
on('wave', drawWaves);
on('liked', () => { drawTrack(); if (ui.open) $('.p-title .heart')?.classList.toggle('on', !!P.current?.liked); });

app.classList.toggle('panel', ui.open && innerWidth > 1180);
if (innerWidth <= 1180) ui.open = false;
drawTrack();
drawState();
drawPanel();
requestAnimationFrame(drawWaves);
