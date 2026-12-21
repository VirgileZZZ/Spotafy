// Réglages. Sur téléphone, seul le son est proposé : le reste concerne le PC.

import { $, $$, S, DESKTOP, api, ask, attempt, esc, fire, icon, on, plural, store, toast } from './core.js';
import { BANDS, P, PRESETS, set } from './player.js';
import { page, route } from './views.js';

let tools = null, wh = null, dc = { online: false }, chans = [];
const prog = {};

const toggle = (id, label, sub, v) => `<label class="opt"><span class="two"><b>${label}</b>${sub ? `<small>${sub}</small>` : ''}</span><input type="checkbox" class="sw" id="${id}" ${v ? 'checked' : ''}></label>`;
const line = (label, sub, right) => `<div class="opt"><span class="two"><b>${label}</b><small>${sub}</small></span>${right}</div>`;
const select = (id, opts, v) => `<select id="${id}">${opts.map(([k, l]) => `<option value="${k}" ${k === v ? 'selected' : ''}>${l}</option>`).join('')}</select>`;
const mo = n => (n >= 1000 ? (n / 1000).toFixed(1).replace('.', ',') + ' Go' : n + ' Mo');

function sound() {
  return `<section id="s-son"><h2>Son</h2>
    ${toggle('norm', 'Même volume partout', 'Chaque morceau est mesuré, puis ajusté au même niveau perçu.', P.norm)}
    ${DESKTOP ? line('Fondu entre les morceaux', P.fade ? `${P.fade} secondes` : 'Désactivé : enchaînement direct', `<input type="range" id="fade" min="0" max="12" value="${P.fade}" style="--v:${P.fade / 12 * 100}%" aria-label="Durée du fondu">`) : ''}
    ${toggle('eqon', 'Égaliseur', '', P.eqOn)}
    <div class="eq ${P.eqOn ? '' : 'off'}"><div class="chips">${Object.keys(PRESETS).map(k => `<button class="chip ${PRESETS[k].join() === P.eq.join() ? 'on' : ''}" data-preset="${k}">${k}</button>`).join('')}</div>
      <div class="bands">${BANDS.map((f, i) => `<label><input type="range" min="-12" max="12" step="1" value="${P.eq[i]}" data-band="${i}" aria-label="${f} Hz"><b>${P.eq[i] > 0 ? '+' : ''}${P.eq[i]}</b><small>${f < 1000 ? f : f / 1000 + ' k'}</small></label>`).join('')}</div></div></section>`;
}

function whisperRows() {
  if (!wh) return '<p class="hint">Vérification…</p>';
  const s = S.settings, row = (kind, o, name, sub, cur) => {
    const p = prog[o.id];
    return `<div class="opt pickable ${cur && o.installed ? 'cur' : ''}"><span class="two"><b>${name}</b><small>${p !== undefined ? `Téléchargement ${p} %` : sub}</small></span>
      ${p !== undefined ? `<span class="ring" style="--p:${p}%"></span>` : o.installed
      ? `${cur ? '<span class="tag">Utilisé</span>' : `<button class="btn ghost" data-use="${kind}" data-id="${o.id}">Utiliser</button>`}<button class="ib" data-wh="remove" data-kind="${kind}" data-id="${o.id}" aria-label="Désinstaller ${name}">${icon('trash')}</button>`
      : `<button class="btn" data-wh="install" data-kind="${kind}" data-id="${o.id}">Installer · ${mo(o.size)}</button>`}</div>`;
  };
  const auto = s.whisperBackend === 'auto' ? (wh.builds.find(b => b.id === 'cuda' && b.installed) ? 'cuda' : 'cpu') : s.whisperBackend;
  return `<h3>Moteur de transcription</h3>${row('build', wh.builds[1], 'Carte graphique', wh.gpu ? `${esc(wh.gpu)}, beaucoup plus rapide` : 'Aucune carte NVIDIA détectée', auto === 'cuda')}
    ${row('build', wh.builds[0], 'Processeur', 'Fonctionne partout', auto === 'cpu')}
    <h3>Modèle</h3>${wh.models.map(m => row('model', m, m.name, m.note, s.whisperModel === m.id)).join('')}`;
}

function phone() {
  const p = S.settings.phone;
  return `<section id="s-tel"><h2>Téléphone</h2>
    ${toggle('phoneEnabled', 'Écouter depuis mon téléphone', 'Sur le même Wi-Fi, tant que Spotafy est ouvert sur ce PC.', S.settings.phoneEnabled)}
    ${p?.qr ? `<div class="qr"><div class="code">${p.qr}</div><div><p>Scanne ce code avec l'appareil photo du téléphone. Ajoute ensuite la page à l'écran d'accueil pour la retrouver comme une appli.</p>
      <p class="hint">${esc(p.address)} · Si rien ne s'ouvre, autorise Spotafy dans le pare-feu Windows (réseaux privés).</p>
      <button class="btn ghost" id="renew">Déconnecter tous les téléphones</button></div></div>` : p?.error ? `<p class="warn">${icon('warn')}${esc(p.error)}</p>` : ''}</section>`;
}

function discord() {
  return `<section id="s-discord"><h2>Discord</h2>
    ${dc.online ? `${line(esc(dc.user), dc.channelName ? `Dans le salon ${esc(dc.channelName)}` : 'Choisis un salon vocal', '<button class="btn ghost" id="dc-stop">Déconnecter</button>')}
      ${line('Salon vocal', 'Le bot y joue ce que tu écoutes.', `<select id="dc-chan"><option value="">Choisir…</option>${chans.map(c => `<option value="${c.id}" ${c.id === dc.channel ? 'selected' : ''}>${esc(c.guild)} : ${esc(c.name)}</option>`).join('')}</select>`)}
      ${toggle('dc-only', 'Couper le son du PC', 'N\'écouter que dans le salon.', P.discordOnly)}`
    : `<p class="hint">Un bot joue ta musique dans un salon vocal. Crée une application sur le <a href="https://discord.com/developers/applications" target="_blank" rel="noopener">portail Discord</a>, invite le bot sur ton serveur avec les droits « Se connecter » et « Parler », puis colle son token ici.</p>
      <form class="row" id="dc-form"><label class="field inline"><span class="vh">Token du bot</span><input type="password" id="dc-token" autocomplete="off" placeholder="Token du bot" value="${esc(store.get('discord', ''))}"></label><button class="btn main">Connecter</button></form>`}</section>`;
}

function draw() {
  const el = $('#main'), s = S.settings;
  if (route().name !== 'settings') return;
  if (!DESKTOP) { el.innerHTML = `<header class="head"><div class="head-t"><h1>Réglages</h1></div></header><div class="set">${sound()}</div>`; return; }
  if (!s) return;
  const y = el.scrollTop;
  el.innerHTML = `<header class="head"><div class="head-t"><h1>Réglages</h1></div></header>
  <nav class="jump">${[['musique', 'Musique'], ['son', 'Son'], ['paroles', 'Paroles'], ['tel', 'Téléphone'], ['discord', 'Discord'], ['app', 'Application']].map(([k, l]) => `<button class="chip" data-jump="${k}">${l}</button>`).join('')}</nav>
  <div class="set">
  <section id="s-musique"><h2>Musique</h2>
    ${line('Dossier', esc(s.musicDir), '<button class="btn ghost" id="open-dir">Ouvrir</button><button class="btn" id="pick-dir">Changer</button>')}
    ${line('Format des téléchargements', 'M4A garde le son d\'origine et s\'affiche partout, y compris dans le Lecteur multimédia Windows.', select('format', [['m4a', 'M4A (conseillé)'], ['mp3', 'MP3'], ['opus', 'Opus']], s.format))}
    ${line('Outils de téléchargement', tools ? `yt-dlp ${tools.ytdlp || 'absent'} · ffmpeg ${esc(String(tools.ffmpeg || 'absent').split('-')[0])}. Mis à jour automatiquement.` : 'Vérification…', '<button class="btn ghost" id="upd-tools">Mettre à jour</button>')}
    ${line('Cookies YouTube', tools?.cookies ? 'Importés. Utilisés seulement si YouTube bloque.' : 'Utiles si YouTube demande de prouver que tu n\'es pas un robot.', `${tools?.cookies ? '<button class="btn ghost" id="ck-del">Supprimer</button>' : ''}<button class="btn" id="ck">Importer</button>`)}
    ${line('Ancienne version de Spotafy', 'Récupère ses musiques, playlists et favoris.', '<button class="btn" id="legacy">Choisir le dossier</button>')}</section>
  ${sound()}
  <section id="s-paroles"><h2>Paroles</h2>
    ${toggle('autoLyrics', 'Chercher les paroles à chaque téléchargement', 'Sur LRCLIB, une base de paroles synchronisées écrites par des humains.', s.autoLyrics)}
    <p class="hint">Quand un morceau n'est pas en ligne, Spotafy peut l'écouter et transcrire la voix, sur ton PC.</p>
    <div id="wh">${whisperRows()}</div>
    ${toggle('aiEnabled', 'Modèle de langage local', 'Récite de mémoire, sans synchronisation, et peut se tromper.', s.aiEnabled)}
    ${s.aiEnabled ? `<div class="row"><label class="field inline"><span>Adresse</span><input data-set="aiEndpoint" value="${esc(s.aiEndpoint)}"></label><label class="field inline"><span>Modèle</span><input data-set="aiModel" value="${esc(s.aiModel)}"></label></div>` : ''}</section>
  ${phone()}${discord()}
  <section id="s-app"><h2>Application</h2>
    ${toggle('closeToTray', 'Continuer la musique quand je ferme la fenêtre', 'Spotafy reste près de l\'horloge. Clic droit sur son icône pour quitter.', s.closeToTray)}
    ${line('Raccourcis clavier', 'Espace, flèches, Ctrl + F…', '<button class="btn ghost" id="keys">Voir</button>')}
    <p class="hint">Spotafy ${esc(s.version)}</p></section></div>`;
  el.scrollTop = y;
}

const loadTools = async () => { try { tools = await api('/api/tools'); } catch { tools = {}; } draw(); };
const loadWh = async () => { try { wh = await api('/api/whisper'); } catch { return; } const e = $('#wh'); if (e) e.innerHTML = whisperRows(); };
const save = async o => { const r = await attempt(() => api('/api/settings', o)); if (r) S.settings = r; draw(); };

page('settings', (el, _, keep) => {
  if (keep) return;
  el.innerHTML = '';
  draw();
  if (!DESKTOP) return;
  api('/api/settings').then(s => { S.settings = s; draw(); }).catch(() => {});
  loadTools();
  loadWh();
  api('/api/discord/status', {}).then(async d => { dc = d; if (d.online) chans = await api('/api/discord/channels', {}); draw(); }).catch(() => {});
});

export function shortcuts() {
  const k = [['Espace', 'Lecture / pause'], ['← →', 'Reculer / avancer de 5 s'], ['Ctrl + ← →', 'Précédent / suivant'], ['↑ ↓', 'Volume'], ['Ctrl + F', 'Filtrer la liste'], ['Ctrl + K', 'Chercher en ligne'],
    ['L', 'Ajouter aux favoris'], ['S', 'Aléatoire'], ['R', 'Répéter'], ['M', 'Couper le son'], ['P', 'Paroles'], ['Q', 'Panneau de lecture'], ['Ctrl / Maj + clic', 'Sélectionner plusieurs morceaux'], ['Suppr', 'Retirer de la playlist']];
  ask({ title: 'Raccourcis clavier', ok: 'Fermer', body: `<dl class="keys">${k.map(([a, b]) => `<dt>${a}</dt><dd>${b}</dd>`).join('')}</dl>` });
}

const M = $('#main');
M.addEventListener('change', async e => {
  if (route().name !== 'settings') return;
  const t = e.target;
  if (t.id === 'norm') set.norm(t.checked);
  else if (t.id === 'eqon') { set.eq(t.checked); draw(); } else if (t.id === 'dc-only') set.discordOnly(t.checked);
  else if (['autoLyrics', 'closeToTray', 'phoneEnabled', 'aiEnabled'].includes(t.id)) save({ [t.id]: t.checked });
  else if (t.id === 'format') save({ format: t.value });
  else if (t.dataset.set) save({ [t.dataset.set]: t.value.trim() });
  else if (t.id === 'dc-chan' && t.value) {
    const r = await attempt(() => api('/api/discord/join', { channel: t.value }));
    if (r) { dc = r; set.discord(true); }
    draw();
  }
});
M.addEventListener('input', e => {
  const t = e.target;
  if (t.id === 'fade') { set.fade(+t.value); t.style.setProperty('--v', t.value / 12 * 100 + '%'); t.closest('.opt').querySelector('small').textContent = P.fade ? `${P.fade} secondes` : 'Désactivé : enchaînement direct'; }
  if (t.dataset.band) {
    const b = [...P.eq];
    b[t.dataset.band] = +t.value;
    set.eq(P.eqOn, b);
    t.nextElementSibling.textContent = (t.value > 0 ? '+' : '') + t.value;
    $$('[data-preset]').forEach(c => c.classList.toggle('on', PRESETS[c.dataset.preset].join() === b.join()));
  }
});
M.addEventListener('submit', async e => {
  if (e.target.id !== 'dc-form') return;
  e.preventDefault();
  const token = $('#dc-token').value.trim(), b = $('button', e.target);
  b.disabled = true; b.textContent = 'Connexion…';
  const r = await attempt(() => api('/api/discord/start', { token }));
  if (r) { dc = r; store.set('discord', token); chans = await api('/api/discord/channels', {}).catch(() => []); }
  draw();
});
M.addEventListener('click', async e => {
  if (route().name !== 'settings') return;
  const b = e.target.closest('button');
  if (!b) return;
  if (b.dataset.jump) return $('#s-' + b.dataset.jump).scrollIntoView({ behavior: 'smooth' });
  if (b.dataset.preset) { set.eq(true, PRESETS[b.dataset.preset]); return draw(); }
  if (b.dataset.use) return save(b.dataset.use === 'model' ? { whisperModel: b.dataset.id } : { whisperBackend: b.dataset.id }).then(loadWh);
  if (b.dataset.wh) {
    const { kind, id, wh: a } = b.dataset;
    if (a === 'remove') { await attempt(() => api('/api/whisper', { kind, id, remove: true }), 'Désinstallé'); return loadWh(); }
    prog[id] = 0;
    $('#wh').innerHTML = whisperRows();
    await attempt(() => api('/api/whisper', { kind, id }), 'Installé');
    delete prog[id];
    // Premier modèle installé : autant l'utiliser tout de suite.
    if (kind === 'model' && !wh.models.some(m => m.id === S.settings.whisperModel && m.installed)) await save({ whisperModel: id });
    return loadWh();
  }
  switch (b.id) {
    case 'open-dir': return attempt(() => api('/api/reveal/music', {}));
    case 'pick-dir': {
      const r = await attempt(() => api('/api/pick-folder', {}));
      if (r?.path && await attempt(() => api('/api/music-dir', { path: r.path }), 'Dossier changé')) { S.settings = await api('/api/settings'); draw(); }
      return;
    }
    case 'upd-tools': b.disabled = true; b.textContent = 'Mise à jour…'; tools = await attempt(() => api('/api/tools', {}), 'Outils à jour') || tools; return draw();
    case 'ck': {
      const r = await ask({ title: 'Importer les cookies YouTube', ok: 'Importer', body: `<ol><li>Installe l'extension « Get cookies.txt LOCALLY » dans ton navigateur.</li><li>Ouvre youtube.com, connecté à ton compte.</li><li>Clique sur l'extension, puis Export, et choisis le fichier ici.</li></ol>
        <label class="field"><span>Fichier cookies.txt</span><input type="file" name="file" accept=".txt"></label><p class="hint">Ces cookies donnent accès à ton compte : ils restent sur ce PC et ne servent qu'à YouTube.</p>` });
      if (r?.file?.size) { await attempt(async () => api('/api/cookies', { text: await r.file.text() }), 'Cookies importés'); loadTools(); }
      return;
    }
    case 'ck-del': await attempt(() => api('/api/cookies', { text: '' }), 'Cookies supprimés'); return loadTools();
    case 'legacy': {
      const r = await attempt(() => api('/api/pick-folder', {}));
      if (!r?.path) return;
      b.disabled = true; b.textContent = 'Import…';
      const x = await attempt(() => api('/api/legacy', { path: r.path }));
      if (x) toast(`${plural(x.imported, 'morceau récupéré', 'morceaux récupérés')}, ${plural(x.playlists, 'playlist')}`);
      return draw();
    }
    case 'renew': await attempt(() => api('/api/phone/renew', {}), 'Nouveau code créé'); return api('/api/settings').then(s => { S.settings = s; draw(); });
    case 'dc-stop': dc = await attempt(() => api('/api/discord/stop', {})) || dc; set.discord(false); return draw();
    case 'keys': return shortcuts();
  }
});
on('whisper', e => { if (e.status === 'installing') { prog[e.key] = e.percent; const w = $('#wh'); if (w) w.innerHTML = whisperRows(); } });
on('legacy', e => { const b = $('#legacy'); if (b && !e.finished) b.textContent = `Import ${e.done} / ${e.total}`; });
on('redraw', () => { if (route().name === 'settings') draw(); });
export { fire };
