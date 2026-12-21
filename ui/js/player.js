// Lecture : deux platines pour enchaîner sans blanc (ou en fondu), volume
// égalisé, égaliseur, file d'attente.

import { S, DESKTOP, TOUCH, api, artist, coverUrl, fire, on, store, toast } from './core.js';

// Sur téléphone, le traitement audio du navigateur est coupé dès que l'écran
// se verrouille : on lit alors directement, sans égaliseur.
const GRAPH = !TOUCH;
export const BANDS = [60, 150, 400, 1000, 2400, 6000, 14000];
export const PRESETS = {
  Plat: [0, 0, 0, 0, 0, 0, 0], Basses: [6, 5, 2, 0, 0, 0, 0], Voix: [-3, -1, 1, 4, 4, 1, 0],
  Aigus: [0, 0, 0, 0, 2, 5, 6], Pop: [2, 3, 0, -1, 1, 3, 3], Nuit: [-6, -3, 0, 2, 1, -2, -4],
};

export const P = {
  current: null, playing: false, wave: '', waveFor: null,
  list: [], base: [], pos: -1, manual: [], source: '',
  shuffle: false, repeat: 'off', volume: 0.8, muted: false,
  norm: true, fade: 0, eqOn: false, eq: [...PRESETS.Plat],
  discord: false, discordOnly: false,
};
Object.assign(P, store.get('audio', {}));
P.discord = false;

const saveAudio = () => store.set('audio', {
  shuffle: P.shuffle, repeat: P.repeat, volume: P.volume, norm: P.norm, fade: P.fade, eqOn: P.eqOn, eq: P.eq, discordOnly: P.discordOnly,
});

let ctx, master, analyser, filters, level;
const decks = [0, 1].map(() => {
  const el = new Audio();
  el.preload = 'auto';
  return { el, id: null, gain: null };
});
let active = 0;
const deck = () => decks[active];

function graph() {
  if (!GRAPH || ctx) return;
  ctx = new AudioContext({ latencyHint: 'playback' });
  filters = BANDS.map((f, i) => {
    const b = ctx.createBiquadFilter();
    b.type = i === 0 ? 'lowshelf' : i === BANDS.length - 1 ? 'highshelf' : 'peaking';
    b.frequency.value = f;
    b.Q.value = 1;
    return b;
  });
  const limiter = ctx.createDynamicsCompressor();
  Object.assign(limiter.threshold, { value: -1.5 });
  limiter.knee.value = 0; limiter.ratio.value = 20; limiter.attack.value = 0.002; limiter.release.value = 0.12;
  master = ctx.createGain();
  analyser = ctx.createAnalyser();
  analyser.fftSize = 1024;
  level = new Float32Array(analyser.fftSize);
  const chain = [...filters, limiter, analyser, master, ctx.destination];
  chain.reduce((a, b) => { a.connect(b); return b; });
  for (const d of decks) {
    d.gain = ctx.createGain();
    ctx.createMediaElementSource(d.el).connect(d.gain).connect(chain[0]);
  }
  applyEq();
  applyVolume();
}

/** Volume instantané (0 à 1), pour animer la forme d'onde. */
export function loudness() {
  if (!analyser || !P.playing) return 0;
  analyser.getFloatTimeDomainData(level);
  let s = 0;
  for (const v of level) s += v * v;
  return Math.min(1, Math.sqrt(s / level.length) * 3);
}

function applyEq() { filters?.forEach((f, i) => f.gain.setTargetAtTime(P.eqOn ? P.eq[i] : 0, ctx.currentTime, 0.05)); }
function applyVolume() {
  const v = P.muted || (P.discord && P.discordOnly) ? 0 : P.volume ** 2;
  if (master) master.gain.setTargetAtTime(v, ctx.currentTime, 0.02);
  else decks.forEach(d => { d.el.volume = v; });
}
/** Gain qui amène chaque morceau au même volume perçu (−14 LUFS). */
function normGain(t) {
  if (!P.norm) return 1;
  const db = Math.max(-16, Math.min(9, -14 - (t?.lufs ?? -10)));
  const g = 10 ** (db / 20);
  return g > 1 && t?.peak ? Math.min(g, Math.max(1, 0.98 / t.peak)) : g;
}
function setGain(d, v, ramp = 0) {
  if (!d.gain) return;
  const g = d.gain.gain, now = ctx.currentTime;
  g.cancelScheduledValues(now);
  if (ramp) { g.setValueAtTime(g.value, now); g.linearRampToValueAtTime(v, now + ramp); } else g.setValueAtTime(v, now);
}

export const set = {
  volume(v) { P.volume = Math.max(0, Math.min(1, v)); P.muted = false; applyVolume(); saveAudio(); fire('player'); },
  mute() { P.muted = !P.muted; applyVolume(); fire('player'); },
  norm(v) { P.norm = v; setGain(deck(), normGain(P.current), 0.3); saveAudio(); },
  fade(v) { P.fade = v; saveAudio(); },
  eq(on, bands) { P.eqOn = on; if (bands) P.eq = [...bands]; applyEq(); saveAudio(); },
  discord(on) { P.discord = on; applyVolume(); if (on) syncDiscord(); },
  discordOnly(v) { P.discordOnly = v; applyVolume(); saveAudio(); },
  shuffle() {
    P.shuffle = !P.shuffle;
    const cur = P.list[P.pos];
    P.list = P.shuffle ? shuffled(P.base, cur) : [...P.base];
    P.pos = P.shuffle && cur ? 0 : P.list.indexOf(cur);
    saveAudio(); prepared = null; fire('player'); fire('queue');
  },
  repeat() { P.repeat = { off: 'all', all: 'one', one: 'off' }[P.repeat]; saveAudio(); fire('player'); },
};

function shuffled(ids, first) {
  const a = ids.filter(x => x !== first);
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [a[i], a[j]] = [a[j], a[i]];
  }
  return first ? [first, ...a] : a;
}

/* ------------------------------ file d'attente --------------------------- */

/** Lit une liste à partir d'un morceau (ou au hasard si `id` est absent). */
export function playList(ids, id, source = '', shuffle = P.shuffle) {
  if (!ids.length) return;
  if (shuffle !== P.shuffle) { P.shuffle = shuffle; saveAudio(); }
  P.base = [...ids];
  P.source = source;
  P.list = P.shuffle ? shuffled(ids, id) : [...ids];
  P.pos = id ? P.list.indexOf(id) : 0;
  start(P.list[P.pos]);
  fire('queue');
}
export function enqueue(ids, first = false) {
  if (first) P.manual.unshift(...ids); else P.manual.push(...ids);
  if (!P.current) next();
  else toast(first ? 'Lecture juste après' : 'Ajouté à la file');
  prepared = null;
  fire('queue');
}
/** Prochain morceau, sans l'entamer : { id, manual, pos }. */
function peek() {
  while (P.manual.length && !S.byId.has(P.manual[0])) P.manual.shift();
  if (P.manual.length) return { id: P.manual[0], manual: true };
  for (let i = P.pos + 1; i < P.list.length; i++) if (S.byId.has(P.list[i])) return { id: P.list[i], pos: i };
  if (P.repeat !== 'off') for (let i = 0; i < P.list.length; i++) if (S.byId.has(P.list[i])) return { id: P.list[i], pos: i };
  return null;
}
export const upcoming = (n = 60) => ({
  manual: P.manual.filter(id => S.byId.has(id)),
  list: P.list.slice(P.pos + 1).filter(id => S.byId.has(id)).slice(0, n),
});
export function dequeue(id, manual) {
  if (manual) P.manual.splice(P.manual.indexOf(id), 1);
  else {
    const i = P.list.indexOf(id, P.pos + 1);
    if (i > 0) P.list.splice(i, 1);
  }
  prepared = null;
  fire('queue');
}
export function jump(id, manual) {
  if (manual) P.manual.splice(0, P.manual.indexOf(id) + 1);
  else P.pos = P.list.indexOf(id, P.pos + 1);
  start(id);
  fire('queue');
}

/* --------------------------------- platines ------------------------------ */

let prepared = null, counted = false, failures = 0, seekTo = 0;

function load(d, id) {
  if (d.id === id && !d.el.error) { d.el.currentTime = 0; return; }
  d.id = id;
  d.el.src = `/media/${id}`;
}

function begin(id, fade = 0) {
  const t = S.byId.get(id);
  if (!t) return;
  graph();
  ctx?.resume();
  const old = deck();
  // L'autre platine a déjà chargé ce morceau, ou l'ancien doit finir en fondu.
  if (fade || prepared === id) active = 1 - active;
  const d = deck();
  prepared = null;
  load(d, id);
  P.current = t;
  P.playing = true;
  counted = false;
  if (d !== old) {
    if (fade) {
      setGain(old, 0, fade);
      setTimeout(() => { if (deck() !== old) old.el.pause(); }, fade * 1000 + 80);
    } else old.el.pause();
  }
  if (fade) { setGain(d, 0); setGain(d, normGain(t), fade); } else setGain(d, normGain(t));
  if (seekTo) { d.el.currentTime = seekTo; seekTo = 0; }
  d.el.play().then(() => { failures = 0; }).catch(e => { if (e.name === 'NotAllowedError') { P.playing = false; fire('player'); } });
  changed();
  syncDiscord();
}
const start = id => { seekTo = 0; begin(id); };

async function changed() {
  const t = P.current;
  P.wave = P.waveFor === t?.id ? P.wave : '';
  fire('track');
  fire('player');
  session();
  if (DESKTOP) api('/api/now', { title: t ? (t.artist ? `${t.title} · ${t.artist}` : t.title) : '' }).catch(() => {});
  if (!t || P.waveFor === t.id) return;
  try {
    const w = await api(`/api/wave/${t.id}`);
    if (P.current?.id !== t.id) return;
    P.wave = w.wave; P.waveFor = t.id;
    if (t.lufs === undefined) { Object.assign(P.current, { lufs: w.lufs, peak: w.peak }); setGain(deck(), normGain(P.current), 0.6); }
    fire('wave');
  } catch { /* forme d'onde indisponible : barre simple */ }
}

export function toggle() {
  if (!P.current) return playList(S.tracks.map(t => t.id), null, 'Tous les titres');
  P.playing ? pause() : resume();
}
function resume() {
  graph();
  ctx?.resume();
  const d = deck();
  if (d.id !== P.current.id) return begin(P.current.id);
  setGain(d, normGain(P.current));
  P.playing = true;
  d.el.play().catch(() => {});
  fire('player'); session(); syncDiscord();
}
export function pause() {
  P.playing = false;
  decks.forEach(d => d.el.pause());
  fire('player'); session(); persist();
  if (P.discord) api('/api/discord/pause', {}).catch(() => {});
}
export function next(auto = false, fade = 0) {
  if (auto && P.repeat === 'one') return begin(P.current.id);
  const n = peek();
  if (!n) { if (auto) { pause(); seek(0); } return; }
  if (n.manual) P.manual.shift(); else P.pos = n.pos;
  seekTo = 0;
  begin(n.id, fade);
  fire('queue');
}
export function prev() {
  if (now() > 4 || P.pos <= 0) return seek(0);
  P.pos--;
  start(P.list[P.pos]);
  fire('queue');
}
export const now = () => (deck().id === P.current?.id ? deck().el.currentTime : seekTo) || 0;
export const length = () => P.current?.dur || deck().el.duration || 0;
let discordTimer;
export function seek(s) {
  if (!P.current) return;
  s = Math.max(0, Math.min(length() - 0.3, s));
  if (deck().id === P.current.id) deck().el.currentTime = s; else seekTo = s;
  fire('time');
  clearTimeout(discordTimer);
  discordTimer = setTimeout(syncDiscord, 250);
}

for (const d of decks) {
  d.el.addEventListener('timeupdate', () => {
    if (d !== deck() || !P.current) return;
    fire('time');
    const at = d.el.currentTime, left = (d.el.duration || length()) - at;
    if (!counted && (at > 30 || at > length() / 2)) {
      counted = true;
      const t = P.current;
      t.plays = (t.plays || 0) + 1; t.last = Date.now();
      api(`/api/played/${t.id}`, {}).catch(() => {});
    }
    if (!P.playing || P.repeat === 'one' || !(left < 12)) return;
    const n = peek();
    if (!n || n.id === P.current.id) return;
    if (prepared !== n.id) { load(decks[1 - active], n.id); prepared = n.id; }
    if (GRAPH && P.fade && left <= P.fade && length() > P.fade * 3) next(true, left);
  });
  d.el.addEventListener('ended', () => { if (d === deck()) next(true); });
  d.el.addEventListener('error', () => {
    if (d !== deck() || !P.playing || !d.el.getAttribute('src')) { if (d !== deck()) { d.id = null; prepared = null; } return; }
    d.id = null;
    toast(`Lecture impossible : ${P.current?.title}`, true);
    // Trois échecs de suite : le problème vient d'ailleurs, on s'arrête.
    if (++failures < 3) setTimeout(() => next(true), 800); else pause();
  });
}

function syncDiscord() {
  if (P.discord && P.playing && P.current) api('/api/discord/play', { id: P.current.id, at: now() }).catch(e => toast(e.message, true));
}

/* --------------------- touches multimédia et reprise --------------------- */

const ms = navigator.mediaSession;
function session() {
  if (!ms) return;
  const t = P.current;
  ms.playbackState = P.playing ? 'playing' : 'paused';
  if (t && ms.metadata?.id !== t.id) {
    ms.metadata = new MediaMetadata({
      title: t.title, artist: artist(t), album: t.album,
      artwork: t.cover ? [{ src: coverUrl(t, true), sizes: '640x640' }] : [],
    });
    ms.metadata.id = t.id;
  }
  try { ms.setPositionState({ duration: length(), position: Math.min(now(), length()) }); } catch { /* durée inconnue */ }
}
if (ms) {
  const h = { play: () => resume(), pause, nexttrack: () => next(), previoustrack: prev, seekto: e => seek(e.seekTime) };
  for (const [k, f] of Object.entries(h)) { try { ms.setActionHandler(k, f); } catch { /* non géré */ } }
}

const persist = () => P.current && store.set('queue', {
  id: P.current.id, at: now(), list: P.list, base: P.base, pos: P.pos, manual: P.manual, source: P.source,
});
setInterval(() => P.playing && persist(), 5000);
addEventListener('pagehide', persist);

let restored = false;
on('library', () => {
  if (P.current) {
    // Le morceau en cours a pu être renommé, modifié ou supprimé.
    const t = S.byId.get(P.current.id);
    if (t) { P.current = t; fire('track'); fire('player'); }
  }
  prepared = null;
  if (restored) return;
  restored = true;
  const q = store.get('queue');
  if (!q || !S.byId.has(q.id)) return;
  Object.assign(P, { list: q.list || [], base: q.base || [], pos: q.pos ?? -1, manual: q.manual || [], source: q.source || '' });
  P.current = S.byId.get(q.id);
  seekTo = q.at || 0;
  changed();
  fire('queue');
  fire('time');
});
