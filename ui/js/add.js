// Ajouter de la musique : recherche en ligne, import de playlists, file.

import { $, S, api, attempt, esc, fire, icon, norm, on, plural, store, time, toast } from './core.js';
import { playList } from './player.js';
import { mainArtist, page, renderNav, route } from './views.js';

const st = { q: '', seq: 0, busy: false, res: null, imp: null, err: '', paste: false };
const LIVE = ['queued', 'searching', 'downloading', 'finishing'];
const isLink = q => /^(https?:\/\/|spotify:)/.test(q.trim());

let have = new Map();
const key = (title, a) => norm(title) + '|' + norm(mainArtist({ artist: a }));
const index = () => { have = new Map(S.tracks.map(t => [key(t.title, t.artist), t.id])); };
const owned = h => have.get(key(h.title, h.artist));
const jobOf = h => S.downloads.jobs.find(j => (h.videoId ? j.hit.videoId === h.videoId : j.hit.title === h.title && j.hit.artist === h.artist));

function state(h, i, list) {
  const j = jobOf(h);
  if (j && LIVE.includes(j.status)) return `<span class="ring" style="--p:${j.percent}%" title="${LABEL[j.status]}"></span>`;
  const id = (j?.trackId && S.byId.has(j.trackId) && j.trackId) || owned(h);
  if (id) return `<button class="ib on" data-play="${id}" title="Dans ta musique : écouter" aria-label="Écouter">${icon('check')}</button>`;
  return `<button class="ib get" data-get="${list}" data-i="${i}" title="Télécharger" aria-label="Télécharger ${esc(h.title)}">${icon('download')}</button>`;
}
const hit = (h, i, list) => `<div class="hit" data-hit="${list}" data-i="${i}"><span class="thumb ${h.song ? '' : 'wide'}">${h.cover ? `<img src="${esc(h.song ? h.cover.replace(/=w\d+-h\d+/, '=w120-h120') : h.cover)}" alt="" loading="lazy" referrerpolicy="no-referrer">` : icon('songs')}</span>
  <span class="two"><b>${esc(h.title)}</b><small>${esc([h.artist, h.album].filter(Boolean).join(' · '))}</small></span><span class="dur">${h.duration ? time(h.duration) : ''}</span>${state(h, i, list)}</div>`;

const LABEL = { queued: 'En attente', searching: 'Recherche', downloading: 'Téléchargement', finishing: 'Finition', done: 'Terminé', exists: 'Déjà dans ta musique', error: 'Échec' };

function queue() {
  const { jobs, pausedFor } = S.downloads;
  if (!jobs.length) return '';
  const live = jobs.filter(j => LIVE.includes(j.status)), bad = jobs.filter(j => j.status === 'error'), done = jobs.length - live.length - bad.length;
  const order = { downloading: 0, finishing: 0, searching: 0, error: 1, queued: 2, done: 3, exists: 3 };
  const rows = [...jobs].sort((a, b) => order[a.status] - order[b.status]).slice(0, 40).map(j => `<div class="job ${j.status}"><span class="two"><b>${esc(j.hit.title)}</b>
      <small>${esc(j.status === 'error' ? j.error : [j.hit.artist, LABEL[j.status] + (j.status === 'downloading' ? ` ${Math.round(j.percent)} %` : '')].filter(Boolean).join(' · '))}</small></span>
      ${j.status === 'downloading' ? `<i style="width:${j.percent}%"></i>` : ''}
      ${j.status === 'error' ? `<button class="ib" data-job="retry" data-id="${j.id}" aria-label="Réessayer">${icon('retry')}</button>` : ''}
      <button class="ib" data-job="remove" data-id="${j.id}" aria-label="${LIVE.includes(j.status) ? 'Annuler' : 'Retirer de la liste'}">${icon('x')}</button></div>`).join('');
  return `<section class="jobs"><div class="sect-h"><h2>Téléchargements</h2><p>${[live.length && `${live.length} en cours`, done && plural(done, 'terminé'), bad.length && plural(bad.length, 'échec')].filter(Boolean).join(' · ')}</p><span class="grow"></span>
      ${bad.length ? '<button class="btn ghost" data-job="retry">Réessayer les échecs</button>' : ''}${live.length > 2 ? '<button class="btn ghost" data-job="cancel">Tout annuler</button>' : ''}${done || bad.length ? '<button class="btn ghost" data-job="clear">Effacer les terminés</button>' : ''}</div>
      ${pausedFor > 0 ? `<p class="warn">${icon('warn')}YouTube limite les téléchargements. Reprise automatique dans ${time(pausedFor)}.</p>` : ''}${rows}${jobs.length > 40 ? `<p class="hint">et ${jobs.length - 40} de plus</p>` : ''}</section>`;
}

function results() {
  if (st.busy) return '<div class="empty"><span class="spin"></span></div>';
  if (st.err) return `<div class="empty"><h2>Ça n'a pas marché</h2><p>${esc(st.err)}</p></div>`;
  if (st.imp) {
    const n = st.imp.tracks.filter(h => !owned(h)).length;
    return `<section><div class="sect-h"><h2>${esc(st.imp.name)}</h2><p>${plural(st.imp.tracks.length, 'titre')}, ${n ? `${n} à télécharger` : 'tous déjà dans ta musique'}</p></div>
      ${st.imp.note ? `<p class="warn">${icon('info')}${esc(st.imp.note)}</p>` : ''}
      <div class="row"><label class="field inline"><span>Ranger dans la playlist</span><input id="imp-name" value="${esc(st.imp.name)}" placeholder="Aucune playlist"></label>
      <button class="btn main" data-do="import">${icon('download')}Tout ajouter</button></div>
      <div class="hits one">${st.imp.tracks.map((h, i) => hit(h, i, 'imp')).join('')}</div></section>`;
  }
  if (!st.res) return '';
  const { songs, videos } = st.res;
  if (!songs.length && !videos.length) return '<div class="empty"><h2>Aucun résultat</h2><p>Essaie avec moins de mots.</p></div>';
  return `${songs.length ? `<section><div class="sect-h"><h2>Chansons</h2><p>Avec album et pochette</p></div><div class="hits">${songs.map((h, i) => hit(h, i, 'songs')).join('')}</div></section>` : ''}
    ${videos.length ? `<section><div class="sect-h"><h2>Vidéos</h2><p>Remix, lives, versions ralenties</p></div><div class="hits">${videos.map((h, i) => hit(h, i, 'videos')).join('')}</div></section>` : ''}`;
}

async function run(q) {
  st.q = q; st.err = ''; st.res = st.imp = null;
  const n = ++st.seq;
  if (!q.trim()) { st.busy = false; return draw(); }
  st.busy = true;
  draw();
  try {
    const r = st.paste || isLink(q) ? { imp: await api('/api/import', { text: q }) } : { res: await api('/api/search?q=' + encodeURIComponent(q)) };
    if (n === st.seq) Object.assign(st, r);
  } catch (e) { if (n === st.seq) st.err = e.message; }
  if (n === st.seq) { st.busy = false; draw(); }
}
const draw = () => { const r = $('#add-res'); if (r) { index(); r.innerHTML = results(); } };
const drawQueue = () => { const r = $('#add-queue'); if (r) r.innerHTML = queue(); };

page('add', (el, _, keep) => {
  if (keep) { draw(); return; }
  const asked = store.get('query');
  if (asked) { store.set('query', null); st.paste = false; }
  el.innerHTML = `<header class="head"><div class="head-t"><h1>Ajouter de la musique</h1><p class="meta">Les morceaux arrivent dans ton dossier Musique.</p></div></header>
    <form class="ask">${icon('search')}${st.paste
      ? `<textarea id="q" rows="6" placeholder="Colle ici ta liste : une ligne « Artiste - Titre » par morceau, ou une playlist copiée depuis Spotify (Ctrl+A, Ctrl+C)."></textarea>`
      : '<input id="q" type="search" autocomplete="off" spellcheck="false" placeholder="Titre, artiste, ou lien Spotify / YouTube">'}
      <button class="btn main">${st.paste ? 'Lire la liste' : 'Chercher'}</button></form>
    <button class="link" data-do="paste">${st.paste ? 'Revenir à la recherche' : 'Coller une liste de morceaux'}</button>
    <div id="add-queue"></div><div id="add-res"></div>`;
  const q = $('#q', el);
  q.value = asked || st.q;
  let timer;
  q.oninput = () => { clearTimeout(timer); if (!st.paste && !isLink(q.value) && q.value.trim().length > 2) timer = setTimeout(() => run(q.value), 550); };
  q.onpaste = () => setTimeout(() => {
    // Une liste collée dans le champ simple perdrait ses lignes.
    if (isLink(q.value)) { clearTimeout(timer); run(q.value); }
  });
  $('.ask', el).onsubmit = e => { e.preventDefault(); clearTimeout(timer); run(q.value); };
  q.focus();
  drawQueue();
  if (asked) run(asked); else draw();
  return () => clearTimeout(timer);
});

$('#main').addEventListener('paste', e => {
  if (route().name !== 'add' || st.paste || e.target.id !== 'q') return;
  const text = e.clipboardData.getData('text');
  if (text.trim().split('\n').length < 2) return;
  e.preventDefault();
  st.paste = true;
  st.q = text;
  fire('redraw');
  run(text);
});

const enqueue = (items, extra = {}) => attempt(() => api('/api/downloads', { items, ...extra }));
$('#main').addEventListener('click', async e => {
  if (route().name !== 'add') return;
  const g = e.target.closest('[data-get]'), p = e.target.closest('[data-play]'), j = e.target.closest('[data-job]'), d = e.target.closest('[data-do]')?.dataset.do;
  if (g) {
    const l = g.dataset.get === 'imp' ? st.imp.tracks : st.res[g.dataset.get];
    g.outerHTML = '<span class="ring" style="--p:0%"></span>';
    enqueue([l[g.dataset.i]]);
  } else if (p) playList([p.dataset.play], p.dataset.play, 'Recherche');
  else if (j) attempt(() => api('/api/downloads/action', { action: j.dataset.job, id: j.dataset.id }));
  else if (d === 'paste') { st.paste = !st.paste; st.q = ''; st.imp = st.res = null; st.err = ''; fire('redraw'); } else if (d === 'import') {
    const name = $('#imp-name').value.trim();
    const r = await enqueue(st.imp.tracks, name ? { newPlaylist: name } : {});
    if (r) { toast(`${plural(r.added, 'morceau ajouté', 'morceaux ajoutés')} à la file`); st.imp = null; st.q = ''; $('#q').value = ''; draw(); $('#main').scrollTop = 0; }
  }
});

let last = '';
on('downloads', d => {
  S.downloads = d;
  drawQueue();
  const sig = d.jobs.map(j => j.status).join();
  if (sig !== last) { last = sig; renderNav(); if (st.res || st.imp) draw(); } else {
    // Simple avancement : on ne touche qu'aux anneaux.
    document.querySelectorAll('.hit').forEach(h => {
      const l = h.dataset.hit === 'imp' ? st.imp?.tracks : st.res?.[h.dataset.hit], jb = l && jobOf(l[h.dataset.i]);
      if (jb) h.querySelector('.ring')?.style.setProperty('--p', jb.percent + '%');
    });
  }
});
on('library-drawn', () => { if (route().name === 'add') draw(); });
