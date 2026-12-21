// État partagé, appels au moteur, petites fonctions d'affichage.

import { icon } from './icons.js';
export { icon };

export const DESKTOP = location.hostname === '127.0.0.1' || location.hostname === 'localhost';
export const TOUCH = matchMedia('(pointer: coarse)').matches;

export const S = {
  tracks: [], byId: new Map(), playlists: [], likes: [],
  downloads: { jobs: [], pausedFor: 0 },
  settings: null,
  ready: false,
};

export const $ = (q, root = document) => root.querySelector(q);
export const $$ = (q, root = document) => [...root.querySelectorAll(q)];

const ENT = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
export const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ENT[c]);

/** Forme comparable : sans accents, majuscules ni ponctuation. */
export const norm = s => String(s ?? '').normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase()
  .replace(/[^\p{L}\p{N}]+/gu, ' ').trim();

export async function api(path, body, method) {
  const opt = { method: method || (body === undefined ? 'GET' : 'POST'), headers: { 'x-spotafy': '1' } };
  if (body instanceof Blob) opt.body = body;
  else if (body !== undefined) {
    opt.headers['content-type'] = 'application/json';
    opt.body = JSON.stringify(body);
  }
  let r;
  try { r = await fetch(path, opt); } catch { throw new Error('Spotafy ne répond plus. Relance l\'application.'); }
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || `Erreur ${r.status}`);
  return j;
}

/** Appel dont l'échec s'affiche simplement à l'écran. */
export async function attempt(fn, done) {
  try {
    const r = await fn();
    if (done) toast(done);
    return r ?? true;
  } catch (e) {
    toast(e.message, true);
    return null;
  }
}

let toastTimer;
export function toast(msg, bad = false) {
  const t = $('#toast');
  t.textContent = msg;
  t.className = bad ? 'on bad' : 'on';
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.className = ''; }, bad ? 6000 : 2600);
}

export function time(s) {
  s = Math.max(0, Math.floor(s || 0));
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, x = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(m).padStart(2, '0')}:${x}` : `${m}:${x}`;
}
export function span(s) {
  const h = Math.floor(s / 3600), m = Math.round(s % 3600 / 60);
  return h ? `${h} h ${String(m).padStart(2, '0')}` : `${m} min`;
}
export const plural = (n, one, many = one + 's') => `${n.toLocaleString('fr-FR')} ${n > 1 ? many : one}`;

export const coverUrl = (t, big) => `/cover/${t.id}?v=${t.v}${big ? '' : '&s=s'}`;
export const cover = (t, big) => t?.cover
  ? `<img src="${coverUrl(t, big)}" alt="" loading="lazy" decoding="async" draggable="false">`
  : `<span class="nocover">${icon('songs')}</span>`;

export const artist = t => t.artist || 'Artiste inconnu';

/** Réglages propres à cet appareil. */
export const store = {
  get(k, d) { try { return JSON.parse(localStorage.getItem('sp.' + k)) ?? d; } catch { return d; } },
  set(k, v) { try { localStorage.setItem('sp.' + k, JSON.stringify(v)); } catch { /* plein ou bloqué */ } },
};

const subs = {};
export const on = (ev, fn) => { (subs[ev] ||= []).push(fn); };
export const fire = (ev, v) => { for (const f of subs[ev] || []) f(v); };

export async function loadLibrary() {
  const d = await api('/api/library');
  S.tracks = d.tracks;
  for (const t of S.tracks) t.key = norm(`${t.title} ${t.artist} ${t.album}`);
  S.byId = new Map(S.tracks.map(t => [t.id, t]));
  S.playlists = d.playlists;
  S.likes = d.likes;
  S.ready = true;
  fire('library');
}

export async function like(id, on = !S.byId.get(id)?.liked) {
  const t = S.byId.get(id);
  if (!t) return;
  t.liked = on;
  S.likes = on ? [id, ...S.likes] : S.likes.filter(x => x !== id);
  fire('liked', id);
  await attempt(() => api('/api/like', { id, liked: on }));
}

/* ----------------------------- fenêtres et menus ------------------------- */

const menuEl = $('#menu');
let menuItems = [];
/** items : { label, icon, run, bad } | '-' | { title } */
export function menu(x, y, items) {
  menuItems = items.filter(Boolean);
  menuEl.innerHTML = menuItems.map((m, i) => m === '-' ? '<hr>'
    : m.title ? `<p>${esc(m.title)}</p>`
    : `<button role="menuitem" data-i="${i}" class="${m.bad ? 'bad' : ''}">${icon(m.icon || 'playlist')}<span>${esc(m.label)}</span></button>`).join('');
  menuEl.hidden = false;
  const r = menuEl.getBoundingClientRect();
  menuEl.style.left = Math.max(8, Math.min(x, innerWidth - r.width - 8)) + 'px';
  menuEl.style.top = Math.max(8, Math.min(y, innerHeight - r.height - 8)) + 'px';
  $('button', menuEl)?.focus({ preventScroll: true });
}
export const closeMenu = () => { menuEl.hidden = true; };
menuEl.addEventListener('click', e => {
  const b = e.target.closest('button');
  if (!b) return;
  closeMenu();
  menuItems[b.dataset.i].run();
});
menuEl.addEventListener('keydown', e => {
  const all = $$('button', menuEl), i = all.indexOf(document.activeElement);
  if (e.key === 'ArrowDown') all[(i + 1) % all.length].focus();
  else if (e.key === 'ArrowUp') all[(i - 1 + all.length) % all.length].focus();
  else if (e.key === 'Escape') closeMenu();
  else return;
  e.preventDefault();
  e.stopPropagation();
});
addEventListener('pointerdown', e => { if (!menuEl.hidden && !menuEl.contains(e.target)) closeMenu(); }, true);
addEventListener('blur', closeMenu);

const dlg = $('#dialog');
/** Ouvre une fenêtre ; renvoie les champs du formulaire, ou null si annulée. */
export function ask({ title, body = '', ok = 'Valider', bad = false }) {
  dlg.innerHTML = `<form method="dialog"><h2>${esc(title)}</h2>${body}
    <div class="row end"><button value="" class="btn ghost" formnovalidate>Annuler</button>
    <button value="ok" class="btn ${bad ? 'danger' : 'main'}">${esc(ok)}</button></div></form>`;
  dlg.returnValue = '';
  dlg.showModal();
  const first = $('input, textarea', dlg);
  if (first) { first.focus(); first.select?.(); } else $('button[value=ok]', dlg).focus();
  return new Promise(res => {
    dlg.onclose = () => res(dlg.returnValue === 'ok' ? Object.fromEntries(new FormData($('form', dlg))) : null);
  });
}
// Entrée valide au lieu d'activer « Annuler », premier bouton du formulaire.
dlg.addEventListener('keydown', e => {
  if (e.key === 'Enter' && e.target.matches('input')) { e.preventDefault(); $('button[value=ok]', dlg).click(); }
});
dlg.addEventListener('pointerdown', e => { if (e.target === dlg) dlg.close(''); });

export async function askName(title, value = '', ok = 'Créer') {
  const r = await ask({ title, ok, body: `<label class="field"><span>Nom</span><input name="name" maxlength="80" required value="${esc(value)}"></label>` });
  return r?.name?.trim() || null;
}

/* -------------------------------- couleurs ------------------------------- */

const tints = new Map();
/** Couleur dominante d'une pochette, ramenée à une clarté lisible. */
export async function tintOf(t) {
  if (!t?.cover) return null;
  const k = t.id + t.v;
  if (tints.has(k)) return tints.get(k);
  let out = null;
  try {
    const img = new Image();
    img.src = coverUrl(t);
    await img.decode();
    const n = 24, c = new OffscreenCanvas(n, n), g = c.getContext('2d', { willReadFrequently: true });
    g.drawImage(img, 0, 0, n, n);
    const d = g.getImageData(0, 0, n, n).data, bins = Array.from({ length: 24 }, () => [0, 0, 0]);
    let grey = 0;
    for (let i = 0; i < d.length; i += 4) {
      const [r, gr, b] = [d[i] / 255, d[i + 1] / 255, d[i + 2] / 255];
      const max = Math.max(r, gr, b), min = Math.min(r, gr, b), ch = max - min;
      if (ch < 0.07) { grey++; continue; }
      let h = max === r ? (gr - b) / ch : max === gr ? 2 + (b - r) / ch : 4 + (r - gr) / ch;
      h = (h * 60 + 360) % 360;
      const w = ch * (0.4 + max), x = bins[Math.floor(h / 15) % 24];
      x[0] += w; x[1] += h * w; x[2] += ch * w;
    }
    const best = bins.reduce((a, b) => (b[0] > a[0] ? b : a));
    // Pochette en noir et blanc : on garde le vert de Spotafy, plus lisible qu'un gris.
    if (best[0] > 3 && grey < n * n * 0.95) out = `hsl(${Math.round(best[1] / best[0])} ${Math.round(45 + 35 * Math.min(1, best[2] / best[0]))}% 68%)`;
  } catch { /* image illisible : couleur par défaut */ }
  tints.set(k, out);
  return out;
}
