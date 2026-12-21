// Démarrage, événements du moteur, clavier.

import { $, S, DESKTOP, api, attempt, fire, loadLibrary, on, store, toast } from './core.js';
import { P, now, seek, set } from './player.js';
import { filterText, go, render, route } from './views.js';
import { act } from './now.js';
import './add.js';
import { shortcuts } from './settings.js';

on('redraw', () => render());

let libTimer;
function connect() {
  const es = new EventSource('/api/events');
  let lost = false;
  const get = (k, f) => es.addEventListener(k, e => f(JSON.parse(e.data)));
  // Un import émet des rafales : on regroupe.
  get('library', () => { clearTimeout(libTimer); libTimer = setTimeout(() => loadLibrary().catch(() => {}), 150); });
  get('downloads', d => fire('downloads', d));
  get('whisper', d => fire('whisper', d));
  get('legacy', d => fire('legacy', d));
  get('tool', d => toast(`Installation de ${d.name} : ${d.percent} %`));
  get('cmd', d => act(d.cmd));
  es.onerror = () => { lost = true; };
  es.onopen = () => { if (lost) { lost = false; loadLibrary().catch(() => {}); } };
}

addEventListener('keydown', e => {
  if (e.defaultPrevented || $('#dialog').open) return;
  const k = e.key.toLowerCase(), ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && k === 'f') { const f = $('#find') || $('#q'); if (f) { e.preventDefault(); f.focus(); f.select(); } return; }
  if (ctrl && k === 'k') { e.preventDefault(); return route().name === 'add' ? $('#q')?.focus() : go('add'); }
  const t = e.target;
  if (t.matches('input:not([type=range]):not([type=checkbox]), textarea, select')) { if (k === 'escape') t.blur(); return; }
  if (ctrl) {
    if (k === 'arrowright') act('next'); else if (k === 'arrowleft') act('prev'); else return;
    return e.preventDefault();
  }
  if (e.altKey) return;
  if (t.matches('input[type=range]') && k.startsWith('arrow')) return;
  const map = {
    ' ': () => act('toggle'), arrowright: () => seek(now() + 5), arrowleft: () => seek(now() - 5),
    arrowup: () => set.volume(P.volume + 0.05), arrowdown: () => set.volume(P.volume - 0.05),
    l: () => act('like'), s: () => act('shuffle'), r: () => act('repeat'), m: () => act('mute'), q: () => act('panel'), p: () => act('lyrics'),
    '/': () => $('#find')?.focus(), '?': shortcuts,
    delete: () => {
      const r = route(), ids = [...document.querySelectorAll('.tr.sel')].map(x => x.dataset.id);
      if (r.name === 'playlist' && ids.length) attempt(() => api('/api/playlists', { action: 'remove', id: r.id, tracks: ids }), 'Retiré de la playlist');
    },
  };
  // Espace sur un bouton ciblé au clavier garde son effet normal.
  if (k === ' ' && t.matches('button:focus-visible, a:focus-visible, input[type=checkbox]')) return;
  if (map[k]) { e.preventDefault(); map[k](); }
});
// La fenêtre est une appli : pas de menu de navigateur, sauf pour coller du texte.
if (DESKTOP) addEventListener('contextmenu', e => { if (!e.target.matches('input, textarea')) e.preventDefault(); });

// Sur téléphone, la page peut s'installer comme une appli.
if (!DESKTOP) document.head.append(Object.assign(document.createElement('link'), { rel: 'manifest', href: '/manifest.webmanifest', crossOrigin: 'use-credentials' }));

(async () => {
  render();
  try { await loadLibrary(); } catch (e) { toast(e.message, true); }
  connect();
  api('/api/downloads').then(d => fire('downloads', d)).catch(() => {});
  if (DESKTOP) api('/api/settings').then(s => { S.settings = s; }).catch(() => {});
})();
export { filterText, store };
