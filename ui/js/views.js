// Navigation, listes de morceaux, albums, artistes, playlists.

import {
  $, $$, S, DESKTOP, TOUCH, api, artist, ask, askName, attempt, cover, esc, fire, icon, like, menu, norm, on, plural,
  span, store, time, toast,
} from './core.js';
import { P, enqueue, playList, toggle } from './player.js';

const main = $('#main'), side = $('#side'), tabs = $('#tabs');

/* -------------------------------- navigation ----------------------------- */

export const go = h => { location.hash = '#/' + h; };
export function route() {
  const [name = 'songs', ...rest] = location.hash.replace(/^#\/?/, '').split('/');
  return { name: name || 'songs', id: decodeURIComponent(rest.join('/')) };
}
const pages = {};
export const page = (name, fn) => { pages[name] = fn; };

let cleanup = null, filter = '';
const scrolls = new Map();
let shown = '';
export function render(keep = false) {
  const r = route(), key = location.hash;
  if (!keep || key !== shown) {
    if (shown !== key) { filter = ''; selection.clear(); }
    keep = false;
  }
  const top = keep ? main.scrollTop : scrolls.get(key) || 0;
  cleanup?.();
  cleanup = null;
  cleanup = (pages[r.name] || pages.songs)(main, r.id, keep) || null;
  shown = key;
  main.scrollTop = top;
  main.dispatchEvent(new Event('scroll'));
  renderNav();
}
main.addEventListener('scroll', () => { if (shown === location.hash) scrolls.set(shown, main.scrollTop); }, { passive: true });
addEventListener('hashchange', () => { render(); });

const NAV = [['songs', 'Titres', 'songs'], ['albums', 'Albums', 'albums'], ['artists', 'Artistes', 'artists']];
const SMART = [['liked', 'Favoris', 'heart'], ['recent', 'Ajoutés récemment', 'recent'], ['top', 'Les plus écoutés', 'top']];

export function renderNav() {
  const r = route();
  const link = (h, label, ic, extra = '') =>
    `<a href="#/${h}" class="nav ${location.hash === '#/' + h || (h === 'songs' && !location.hash) ? 'on' : ''}">${icon(ic)}<span>${esc(label)}</span>${extra}</a>`;
  const pls = S.playlists.map(p => {
    const t = S.byId.get(p.tracks.find(i => S.byId.get(i)?.cover));
    return `<a href="#/playlist/${p.id}" class="pl ${r.name === 'playlist' && r.id === p.id ? 'on' : ''}" data-drop="${p.id}" data-pl="${p.id}">
      <span class="thumb">${t ? cover(t) : icon('playlist')}</span><span class="two"><b>${esc(p.name)}</b><small>${plural(p.tracks.length, 'titre')}</small></span></a>`;
  }).join('');
  // Chaque sous-dossier du dossier Musique se lit comme une playlist.
  const dirs = folders().map(([d, l]) => `<a href="#/folder/${encodeURIComponent(d)}" class="pl ${r.name === 'folder' && r.id === d ? 'on' : ''}">
      <span class="thumb">${icon('folder')}</span><span class="two"><b>${esc(d)}</b><small>${plural(l.length, 'titre')}</small></span></a>`).join('');
  const jobs = S.downloads.jobs, live = jobs.filter(j => ['queued', 'searching', 'downloading', 'finishing'].includes(j.status));
  const dl = live.length ? `<em>${live.length}</em>` : '';
  const html = `<div class="brand"><img src="/ui/icon-512.png" alt="">Spotafy</div>
    ${NAV.map(n => link(...n)).join('')}
    <hr>${SMART.map(n => link(...n)).join('').replace('href="#/liked"', 'href="#/liked" data-drop="liked"')}
    <div class="sect"><span>Playlists</span><button class="ib" data-do="new-playlist" title="Nouvelle playlist" aria-label="Nouvelle playlist">${icon('plus')}</button></div>
    <div class="pls">${pls || '<p class="hint">Glisse des morceaux sur une playlist pour les y ranger.</p>'}${dirs ? `<div class="sect"><span>Dossiers</span></div>${dirs}` : ''}</div>
    <div class="foot">${link('add', 'Ajouter de la musique', 'download', dl)}${link('settings', 'Réglages', 'settings')}</div>`;
  if (side.dataset.html !== html) {
    const y = $('.pls', side)?.scrollTop || 0;
    side.innerHTML = html;
    side.dataset.html = html;
    $('.pls', side).scrollTop = y;
  }
  const tab = (h, label, ic, names) => `<a href="#/${h}" class="${names.includes(r.name) ? 'on' : ''}">${icon(ic)}<span>${label}</span>${h === 'add' ? dl : ''}</a>`;
  tabs.innerHTML = tab('songs', 'Titres', 'songs', ['songs', 'search']) + tab('home', 'Bibliothèque', 'home', ['home', 'playlist', 'albums', 'album', 'artists', 'artist', 'liked', 'recent', 'top', 'folder'])
    + tab('add', 'Ajouter', 'download', ['add']) + tab('settings', 'Réglages', 'settings', ['settings']);
}

/* ------------------------------ liste de morceaux ------------------------ */

const selection = new Set();
let lastPick = null, listIds = [], listSource = '';
const ROW = TOUCH ? 62 : 56;

const SORTS = {
  artist: ['Artiste', null],
  title: ['Titre', (a, b) => a.title.localeCompare(b.title, 'fr', { sensitivity: 'base' })],
  album: ['Album', (a, b) => a.album.localeCompare(b.album, 'fr') || a.no - b.no],
  added: ['Date d\'ajout', (a, b) => b.added - a.added],
  dur: ['Durée', (a, b) => a.dur - b.dur],
  plays: ['Écoutes', (a, b) => (b.plays || 0) - (a.plays || 0)],
};

function row(t, i, opt) {
  const cur = P.current?.id === t.id;
  return `<div class="tr ${cur ? 'cur' : ''} ${cur && P.playing ? 'live' : ''} ${selection.has(t.id) ? 'sel' : ''}" data-id="${t.id}" data-i="${i}" draggable="${!TOUCH}"
      role="row" style="transform:translateY(${i * ROW}px)">
    <button class="art" data-do="row-play" aria-label="Lire ${esc(t.title)}">${cover(t)}<span class="over">${cur && P.playing ? icon('pause') : icon('play')}</span></button>
    <span class="two"><b>${esc(t.title)}</b><small>${t.artist ? `<a href="#/artist/${encodeURIComponent(mainArtist(t))}">${esc(t.artist)}</a>` : 'Artiste inconnu'}</small></span>
    <span class="alb">${t.album ? `<a href="#/album/${encodeURIComponent(albumKey(t))}">${esc(t.album)}</a>` : ''}</span>
    <span class="xtra">${esc(opt.extra?.(t) ?? '')}</span>
    <button class="ib heart ${t.liked ? 'on' : ''}" data-do="row-like" aria-label="Favori" aria-pressed="${!!t.liked}">${icon('heart')}</button>
    <span class="dur">${time(t.dur)}</span>
    <button class="ib" data-do="row-menu" aria-label="Plus d'actions">${icon('more')}</button>
  </div>`;
}

/** Liste virtuelle : seules les lignes visibles existent dans la page. */
function trackList(host, ids, opt = {}) {
  listIds = ids;
  listSource = opt.source || '';
  host.className = 'list';
  host.style.height = ids.length * ROW + 'px';
  let range = '';
  const draw = force => {
    const top = main.scrollTop - host.offsetTop, a = Math.max(0, Math.floor(top / ROW) - 6);
    const b = Math.min(ids.length, Math.ceil((top + main.clientHeight) / ROW) + 6);
    const k = a + '-' + b;
    if (k === range && !force) return;
    range = k;
    let h = '';
    for (let i = a; i < b; i++) { const t = S.byId.get(ids[i]); if (t) h += row(t, i, opt); }
    host.innerHTML = h;
  };
  const scroll = () => draw();
  main.addEventListener('scroll', scroll, { passive: true });
  addEventListener('resize', scroll);
  redraw = () => draw(true);
  draw(true);
  if (opt.reorder) reorderable(host, ids, opt.reorder);
  return () => { main.removeEventListener('scroll', scroll); removeEventListener('resize', scroll); redraw = null; };
}
let redraw = null;
on('player', () => redraw?.());
on('liked', () => { route().name === 'liked' ? render(true) : redraw?.(); });

function reorderable(host, ids, save) {
  const mark = document.createElement('i');
  mark.className = 'mark';
  const at = e => Math.max(0, Math.min(ids.length, Math.round((e.clientY - host.getBoundingClientRect().top) / ROW)));
  host.ondragover = e => {
    if (!dragged) return;
    e.preventDefault();
    mark.style.transform = `translateY(${at(e) * ROW}px)`;
    if (!mark.isConnected) host.append(mark);
  };
  host.ondragleave = e => { if (!host.contains(e.relatedTarget)) mark.remove(); };
  host.ondrop = e => {
    if (!dragged) return;
    e.preventDefault();
    const i = at(e), move = new Set(dragged);
    save([...ids.slice(0, i).filter(x => !move.has(x)), ...dragged, ...ids.slice(i).filter(x => !move.has(x))]);
  };
}

/** Page type : en-tête, actions, filtre, tri, liste. */
function listPage(el, keep, o) {
  const sortKey = o.sortable ? store.get('sort.' + o.sortable, o.sort || 'artist') : null;
  const total = o.ids.reduce((s, i) => s + (S.byId.get(i)?.dur || 0), 0);
  el.innerHTML = `<header class="head">
      ${o.art ? `<div class="big-art">${o.art}</div>` : ''}
      <div class="head-t">${o.kicker ? `<p class="kicker">${o.kicker}</p>` : ''}<h1>${esc(o.title)}</h1>
      <p class="meta">${o.meta || `${plural(o.ids.length, 'titre')}${total ? ' · ' + span(total) : ''}`}</p></div></header>
    <div class="tools">
      <button class="btn main" data-do="play-all" ${o.ids.length ? '' : 'disabled'}>${icon('play')}Lecture</button>
      <button class="btn" data-do="shuffle-all" ${o.ids.length ? '' : 'disabled'}>${icon('shuffle')}Aléatoire</button>
      ${o.actions || ''}<span class="grow"></span>
      ${o.sortable ? `<label class="sort"><span class="vh">Trier par</span><select id="sort">${Object.entries(SORTS).map(([k, v]) => `<option value="${k}" ${k === sortKey ? 'selected' : ''}>${v[0]}</option>`).join('')}</select></label>` : ''}
      <label class="find">${icon('search')}<input id="find" type="search" placeholder="Filtrer" value="${esc(filter)}" aria-label="Filtrer cette liste"></label>
    </div><div id="list"></div><div id="after"></div>`;
  let stop = null;
  const fill = () => {
    stop?.();
    const words = norm(filter).split(' ').filter(Boolean);
    let ids = o.ids;
    const cmp = sortKey && SORTS[$('#sort', el).value][1];
    if (cmp) ids = ids.map(i => S.byId.get(i)).sort(cmp).map(t => t.id);
    if (words.length) ids = ids.filter(i => { const k = S.byId.get(i).key; return words.every(w => k.includes(w)); });
    stop = trackList($('#list', el), ids, { ...o, reorder: words.length ? null : o.reorder });
    $('#after', el).innerHTML = ids.length ? '' : words.length
      ? `<div class="empty"><h2>Rien ici pour « ${esc(filter)} »</h2><button class="btn main" data-do="search-online">${icon('search')}Chercher en ligne</button></div>`
      : `<div class="empty">${o.empty || ''}</div>`;
    main.dispatchEvent(new Event('scroll'));
  };
  $('#find', el).oninput = e => { filter = e.target.value; main.scrollTop = Math.min(main.scrollTop, $('.tools', el).offsetTop); fill(); };
  $('#find', el).onkeydown = e => { if (e.key === 'Escape') { filter = e.target.value = ''; fill(); } else if (e.key === 'Enter' && listIds.length) playList(listIds, listIds[0], o.source); };
  if (o.sortable) $('#sort', el).onchange = e => { store.set('sort.' + o.sortable, e.target.value); fill(); };
  fill();
  return () => stop?.();
}
export const filterText = () => filter;

/* ---------------------------------- pages -------------------------------- */

const emptyLibrary = () => `<h2>Ta bibliothèque est vide</h2><p>Dépose des fichiers dans ton dossier Musique, ou cherche un titre en ligne.</p>
  <a class="btn main" href="#/add">${icon('download')}Ajouter de la musique</a>`;

page('songs', (el, _, keep) => listPage(el, keep, {
  title: 'Titres', ids: S.tracks.map(t => t.id), sortable: 'songs', source: 'Titres', empty: S.ready ? emptyLibrary() : '',
}));
page('liked', (el, _, keep) => listPage(el, keep, {
  title: 'Favoris', ids: S.likes.filter(i => S.byId.has(i)), source: 'Favoris',
  empty: '<h2>Aucun favori</h2><p>Clique sur le cœur d\'un morceau pour le retrouver ici.</p>',
}));
const ago = ms => {
  const d = Math.floor((Date.now() - ms) / 864e5);
  return d <= 0 ? 'aujourd\'hui' : d === 1 ? 'hier' : d < 30 ? `il y a ${d} j` : new Date(ms).toLocaleDateString('fr-FR', { day: 'numeric', month: 'short', year: 'numeric' });
};
page('recent', (el, _, keep) => listPage(el, keep, {
  title: 'Ajoutés récemment', source: 'Ajoutés récemment', extra: t => ago(t.added),
  ids: [...S.tracks].sort((a, b) => b.added - a.added).slice(0, 200).map(t => t.id), empty: emptyLibrary(),
}));
page('top', (el, _, keep) => listPage(el, keep, {
  title: 'Les plus écoutés', source: 'Les plus écoutés', extra: t => plural(t.plays, 'écoute'),
  ids: S.tracks.filter(t => t.plays).sort((a, b) => b.plays - a.plays || b.last - a.last).slice(0, 100).map(t => t.id),
  empty: '<h2>Rien pour l\'instant</h2><p>Tes morceaux les plus joués apparaîtront ici.</p>',
}));

const mosaic = ids => {
  const seen = new Set(), l = [];
  for (const i of ids) {
    const t = S.byId.get(i);
    if (t?.cover && !seen.has(t.album || t.id)) { seen.add(t.album || t.id); l.push(t); }
    if (l.length === 4) break;
  }
  return l.length === 4 ? `<span class="mosaic">${l.map(t => cover(t)).join('')}</span>` : l.length ? cover(l[0], true) : `<span class="nocover">${icon('playlist')}</span>`;
};
page('playlist', (el, id, keep) => {
  const p = S.playlists.find(x => x.id === id);
  if (!p) { if (S.ready) go('songs'); return; }
  return listPage(el, keep, {
    title: p.name, ids: p.tracks, source: p.name, art: mosaic(p.tracks), playlist: id,
    actions: `<button class="ib lg" data-do="playlist-menu" data-id="${id}" aria-label="Actions de la playlist">${icon('more')}</button>`,
    empty: '<h2>Playlist vide</h2><p>Glisse des morceaux ici depuis tes titres, ou fais un clic droit puis « Ajouter à une playlist ».</p>',
    reorder: async ids => { p.tracks = ids; render(true); await attempt(() => api('/api/playlists', { action: 'order', id, tracks: ids })); },
  });
});

export const mainArtist = t => (t.artist || '').split(/,| & | feat\.? /i)[0].trim();
const albumKey = t => `${mainArtist(t)}\u001f${t.album}`;

function group(key) {
  const m = new Map();
  for (const t of S.tracks) { const k = key(t); if (k) (m.get(k) || m.set(k, []).get(k)).push(t); }
  return m;
}
/** Grille de pochettes, avec filtre. */
function grid(el, title, one, cards) {
  el.innerHTML = `<header class="head"><div class="head-t"><h1>${title}</h1><p class="meta">${plural(cards.length, one)}</p></div></header>
    <div class="tools"><span class="grow"></span><label class="find">${icon('search')}<input id="find" type="search" placeholder="Filtrer" aria-label="Filtrer"></label></div><div class="grid"></div>`;
  const fill = q => {
    $('.grid', el).innerHTML = cards.filter(c => c.key.includes(q)).map(c =>
      `<a class="card ${c.round ? 'round' : ''}" href="${c.href}">${c.art}<b>${esc(c.name)}</b><small>${esc(c.sub)}</small></a>`).join('')
      || '<div class="empty"><h2>Aucun résultat</h2></div>';
  };
  $('#find', el).oninput = e => { filter = e.target.value; fill(norm(filter)); };
  $('#find', el).value = filter;
  fill(norm(filter));
}
export const folders = () => [...group(t => t.folder)].sort((a, b) => a[0].localeCompare(b[0], 'fr'));
page('folder', (el, id, keep) => {
  const l = S.tracks.filter(t => t.folder === id);
  if (!l.length) { if (S.ready) go('songs'); return; }
  return listPage(el, keep, { title: id, ids: l.map(t => t.id), source: id, sortable: 'folder', art: mosaic(l.map(t => t.id)) });
});
const byName = (a, b) => a.name.localeCompare(b.name, 'fr', { sensitivity: 'base' });
page('albums', el => grid(el, 'Albums', 'album', [...group(t => t.album && albumKey(t))].map(([k, l]) => ({
  name: l[0].album, sub: mainArtist(l[0]) || 'Artiste inconnu', key: norm(l[0].album + ' ' + l[0].artist),
  href: '#/album/' + encodeURIComponent(k), art: cover(l.find(t => t.cover) || l[0]),
})).sort(byName)));
page('artists', el => grid(el, 'Artistes', 'artiste', [...group(mainArtist)].map(([k, l]) => ({
  name: k, sub: plural(l.length, 'titre'), key: norm(k), round: true, href: '#/artist/' + encodeURIComponent(k), art: cover(l.find(t => t.cover) || l[0]),
})).sort(byName)));
page('album', (el, id, keep) => {
  const l = S.tracks.filter(t => t.album && albumKey(t) === id).sort((a, b) => a.no - b.no);
  if (!l.length) { if (S.ready) go('albums'); return; }
  const a = mainArtist(l[0]);
  return listPage(el, keep, {
    title: l[0].album, ids: l.map(t => t.id), source: l[0].album, art: cover(l.find(t => t.cover) || l[0], true),
    kicker: a ? `<a href="#/artist/${encodeURIComponent(a)}">${esc(a)}</a>${l[0].year ? ' · ' + l[0].year : ''}` : '',
  });
});
page('artist', (el, id, keep) => {
  const l = S.tracks.filter(t => mainArtist(t) === id || t.artist.split(', ').includes(id));
  if (!l.length) { if (S.ready) go('artists'); return; }
  return listPage(el, keep, { title: id, ids: l.map(t => t.id), source: id, art: cover(l.find(t => t.cover) || l[0], true) });
});
// Téléphone : la barre latérale devient une page.
page('home', el => {
  const link = ([h, label, ic]) => `<a class="nav" href="#/${h}">${icon(ic)}<span>${label}</span></a>`;
  el.innerHTML = `<header class="head"><div class="head-t"><h1>Bibliothèque</h1></div></header><div class="home">
    ${NAV.slice(1).map(link).join('')}${SMART.map(link).join('')}
    <div class="sect"><span>Playlists</span><button class="ib" data-do="new-playlist" aria-label="Nouvelle playlist">${icon('plus')}</button></div>
    ${S.playlists.map(p => `<a class="pl" href="#/playlist/${p.id}"><span class="thumb">${mosaic(p.tracks)}</span><span class="two"><b>${esc(p.name)}</b><small>${plural(p.tracks.length, 'titre')}</small></span></a>`).join('')}
    ${folders().map(([d, l]) => `<a class="pl" href="#/folder/${encodeURIComponent(d)}"><span class="thumb">${icon('folder')}</span><span class="two"><b>${esc(d)}</b><small>${plural(l.length, 'titre')}</small></span></a>`).join('')}</div>`;
});

/* --------------------------------- actions ------------------------------- */

const picked = id => (selection.has(id) ? listIds.filter(i => selection.has(i)) : [id]);

export async function newPlaylist(tracks = []) {
  const name = await askName('Nouvelle playlist');
  if (!name) return;
  const r = await attempt(() => api('/api/playlists', { action: 'create', name, tracks }), tracks.length ? `Ajouté à ${name}` : null);
  if (r?.id && !tracks.length) go('playlist/' + r.id);
}
const addTo = (p, ids) => attempt(() => api('/api/playlists', { action: 'add', id: p.id, tracks: ids }), `Ajouté à ${p.name}`);
function playlistPicker(x, y, ids) {
  menu(x, y, [{ title: 'Ajouter à' }, { label: 'Nouvelle playlist', icon: 'plus', run: () => newPlaylist(ids) }, S.playlists.length && '-',
    ...S.playlists.map(p => ({ label: p.name, icon: 'playlist', run: () => addTo(p, ids) }))]);
}

export function trackMenu(x, y, id) {
  const ids = picked(id), t = S.byId.get(id), many = ids.length > 1, r = route();
  if (!t) return;
  const pl = r.name === 'playlist' && S.playlists.find(p => p.id === r.id);
  menu(x, y, [
    many && { title: plural(ids.length, 'morceau', 'morceaux') },
    { label: 'Lire juste après', icon: 'next', run: () => enqueue(ids, true) },
    { label: 'Ajouter à la file', icon: 'queue', run: () => enqueue(ids) },
    { label: 'Ajouter à une playlist', icon: 'addto', run: () => playlistPicker(x, y, ids) },
    pl && { label: 'Retirer de cette playlist', icon: 'x', run: () => attempt(() => api('/api/playlists', { action: 'remove', id: pl.id, tracks: ids }), 'Retiré') },
    '-',
    !many && t.album && { label: 'Voir l\'album', icon: 'albums', run: () => go('album/' + encodeURIComponent(albumKey(t))) },
    !many && t.artist && { label: 'Voir l\'artiste', icon: 'artists', run: () => go('artist/' + encodeURIComponent(mainArtist(t))) },
    !many && DESKTOP && { label: 'Modifier les infos', icon: 'edit', run: () => edit(t) },
    DESKTOP && { label: many ? 'Chercher les pochettes' : 'Chercher la pochette', icon: 'image', run: () => findCovers(ids) },
    !many && DESKTOP && { label: 'Afficher dans le dossier', icon: 'folder', run: () => attempt(() => api('/api/reveal/' + id, {})) },
    DESKTOP && '-',
    DESKTOP && { label: 'Supprimer du PC', icon: 'trash', bad: true, run: () => removeTracks(ids) },
  ]);
}

async function findCovers(ids) {
  let ok = 0;
  for (const [i, id] of ids.entries()) {
    toast(ids.length > 1 ? `Recherche des pochettes : ${i + 1} sur ${ids.length}` : 'Recherche de la pochette…');
    try { await api(`/api/track/${id}/cover`, new Blob([])); ok++; } catch { /* compté comme introuvable */ }
  }
  toast(ok ? `${plural(ok, 'pochette ajoutée', 'pochettes ajoutées')}${ok < ids.length ? `, ${ids.length - ok} introuvable(s)` : ''}` : 'Aucune pochette trouvée', !ok);
}

async function edit(t) {
  const f = (n, l, v, x = '') => `<label class="field"><span>${l}</span><input name="${n}" value="${esc(v)}" ${x}></label>`;
  const r = await ask({
    title: 'Modifier les infos', ok: 'Enregistrer',
    body: f('title', 'Titre', t.title, 'required') + f('artist', 'Artiste', t.artist) + f('album', 'Album', t.album) + f('year', 'Année', t.year || '', 'inputmode="numeric" maxlength="4"')
      + `<label class="field"><span>Pochette</span><input type="file" name="file" accept="image/*"></label><p class="hint">${esc(t.file)}</p>`,
  });
  if (!r) return;
  await attempt(async () => {
    await api('/api/track/' + t.id, { title: r.title, artist: r.artist, album: r.album, year: parseInt(r.year, 10) || 0 });
    if (r.file?.size) await api(`/api/track/${t.id}/cover`, r.file);
  }, 'Infos enregistrées');
}

async function removeTracks(ids) {
  const t = S.byId.get(ids[0]);
  const r = await ask({
    title: ids.length > 1 ? `Supprimer ${ids.length} morceaux ?` : 'Supprimer ce morceau ?', bad: true, ok: 'Supprimer',
    body: `<p>${ids.length > 1 ? 'Les fichiers iront' : `« ${esc(t.title)} » ira`} dans la Corbeille de Windows.</p>`,
  });
  if (!r) return;
  await attempt(async () => { for (const id of ids) await api('/api/track/' + id, undefined, 'DELETE'); }, 'Déplacé dans la Corbeille');
  selection.clear();
}

function playlistMenu(x, y, id) {
  const p = S.playlists.find(q => q.id === id);
  menu(x, y, [
    { label: 'Lecture', icon: 'play', run: () => playList(p.tracks, null, p.name, false) },
    { label: 'Ajouter à la file', icon: 'queue', run: () => enqueue(p.tracks) },
    '-',
    { label: 'Renommer', icon: 'edit', run: async () => {
      const name = await askName('Renommer la playlist', p.name, 'Renommer');
      if (name) await attempt(() => api('/api/playlists', { action: 'rename', id, name }));
    } },
    { label: 'Supprimer la playlist', icon: 'trash', bad: true, run: async () => {
      if (await ask({ title: `Supprimer « ${p.name} » ?`, ok: 'Supprimer', bad: true, body: '<p>Les morceaux restent dans ta bibliothèque.</p>' })) {
        await attempt(() => api('/api/playlists', { action: 'delete', id }), 'Playlist supprimée');
      }
    } },
  ]);
}

function pick(e, id, i) {
  if (e.shiftKey && lastPick !== null) for (let k = Math.min(i, lastPick); k <= Math.max(i, lastPick); k++) selection.add(listIds[k]);
  else if (e.ctrlKey || e.metaKey) { selection.has(id) ? selection.delete(id) : selection.add(id); lastPick = i; }
  else { const only = selection.size === 1 && selection.has(id); selection.clear(); if (!only) selection.add(id); lastPick = i; }
  redraw?.();
}
const playRow = id => (P.current?.id === id ? toggle() : playList(listIds, id, listSource));

main.addEventListener('click', e => {
  const a = e.target.closest('[data-do]'), tr = e.target.closest('.tr'), id = tr?.dataset.id;
  switch (a?.dataset.do) {
    case 'row-play': return playRow(id);
    case 'row-like': return void like(id);
    case 'row-menu': { const r = a.getBoundingClientRect(); return trackMenu(r.right - 220, r.bottom + 4, id); }
    case 'play-all': return playList(listIds, null, listSource, false);
    case 'shuffle-all': return playList(listIds, null, listSource, true);
    case 'playlist-menu': { const r = a.getBoundingClientRect(); return playlistMenu(r.left, r.bottom + 6, a.dataset.id); }
    case 'search-online': store.set('query', filter); return go('add');
    case 'new-playlist': return void newPlaylist();
  }
  if (tr && !e.target.closest('a')) TOUCH ? playRow(id) : pick(e, id, +tr.dataset.i);
});
main.addEventListener('dblclick', e => {
  const tr = e.target.closest('.tr');
  if (tr && !TOUCH && !e.target.closest('a,button')) playList(listIds, tr.dataset.id, listSource);
});
main.addEventListener('contextmenu', e => {
  const tr = e.target.closest('.tr');
  if (!tr) return;
  e.preventDefault();
  if (!selection.has(tr.dataset.id)) { selection.clear(); selection.add(tr.dataset.id); lastPick = +tr.dataset.i; redraw?.(); }
  trackMenu(e.clientX, e.clientY, tr.dataset.id);
});
side.addEventListener('click', e => { if (e.target.closest('[data-do="new-playlist"]')) newPlaylist(); });
side.addEventListener('contextmenu', e => {
  const p = e.target.closest('[data-pl]');
  if (p) { e.preventDefault(); playlistMenu(e.clientX, e.clientY, p.dataset.pl); }
});
side.addEventListener('dblclick', e => {
  const p = S.playlists.find(q => q.id === e.target.closest('[data-pl]')?.dataset.pl);
  if (p) playList(p.tracks, null, p.name);
});

/* ------------------------------ glisser-déposer -------------------------- */

let dragged = null;
main.addEventListener('dragstart', e => {
  const tr = e.target.closest?.('.tr');
  if (!tr) return e.preventDefault();
  dragged = picked(tr.dataset.id);
  e.dataTransfer.effectAllowed = 'copyMove';
  e.dataTransfer.setData('text/plain', dragged.map(i => S.byId.get(i).title).join('\n'));
  const g = document.createElement('div');
  g.className = 'dragimg';
  g.textContent = dragged.length > 1 ? plural(dragged.length, 'morceau', 'morceaux') : S.byId.get(dragged[0]).title;
  document.body.append(g);
  e.dataTransfer.setDragImage(g, -12, 12);
  setTimeout(() => g.remove());
});
addEventListener('dragend', () => { dragged = null; $$('.mark').forEach(m => m.remove()); $$('.drop').forEach(d => d.classList.remove('drop')); });
side.addEventListener('dragover', e => {
  const d = e.target.closest('[data-drop]');
  $$('.drop', side).forEach(x => x !== d && x.classList.remove('drop'));
  if (d && dragged) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; d.classList.add('drop'); }
});
side.addEventListener('drop', e => {
  const d = e.target.closest('[data-drop]');
  if (!d || !dragged) return;
  e.preventDefault();
  const ids = dragged;
  if (d.dataset.drop === 'liked') { ids.forEach(i => like(i, true)); toast('Ajouté aux favoris'); } else addTo(S.playlists.find(p => p.id === d.dataset.drop), ids);
});

on('library', () => {
  // On ne réécrit pas une page où l'on est en train de taper.
  if (!['add', 'settings'].includes(route().name)) {
    const typing = document.activeElement?.id === 'find', at = typing && document.activeElement.selectionStart;
    render(true);
    if (typing) { $('#find').focus(); $('#find').setSelectionRange(at, at); }
  } else renderNav();
  fire('library-drawn');
});
