//! API HTTP locale, et accès facultatif depuis le téléphone.

use crate::{library, lyrics, tags, util, yt, App};
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Redirect, Response,
    },
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tower::ServiceExt;

type S = State<Arc<App>>;
type R = Result<Json<Value>, E>;

pub struct E(anyhow::Error);
impl<T: Into<anyhow::Error>> From<T> for E {
    fn from(e: T) -> Self {
        E(e.into())
    }
}
impl IntoResponse for E {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{:#}", self.0) }))).into_response()
    }
}
fn err<T>(m: &str) -> Result<T, E> {
    Err(E(anyhow::anyhow!("{m}")))
}
fn ok() -> R {
    Ok(Json(json!({ "ok": true })))
}

#[derive(rust_embed::RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/../ui"]
struct Ui;

const CSP: &str = "default-src 'self'; img-src 'self' data: blob: https://i.ytimg.com https://*.googleusercontent.com https://*.ggpht.com; \
    media-src 'self' blob:; style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

fn asset(name: &str) -> Response {
    let Some(f) = Ui::get(name) else { return StatusCode::NOT_FOUND.into_response() };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    // Toujours revalidé : une mise à jour de l'appli est visible immédiatement.
    let cache = if name.starts_with("fonts/") { "public, max-age=31536000" } else { "no-cache" };
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_str(mime.as_ref()).unwrap()),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
            (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP)),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        f.data.into_owned(),
    )
        .into_response()
}

async fn ui(Path(p): Path<String>) -> Response {
    asset(&p)
}

/* ------------------------------ bibliothèque ----------------------------- */

async fn get_library(State(a): S) -> Json<Value> {
    let st = a.store.lock();
    let an = a.analysis.lock();
    let liked: std::collections::HashSet<&String> = st.likes.iter().collect();
    let tracks: Vec<Value> = a
        .lib
        .tracks()
        .iter()
        .map(|t| {
            let mut v = json!({
                "id": t.id, "title": t.title, "artist": t.artist, "album": t.album, "genre": t.genre, "year": t.year,
                "no": t.track_no, "dur": t.duration, "cover": t.cover, "lyrics": t.lyrics, "folder": t.folder,
                "added": t.added, "v": t.mtime, "ext": t.ext, "size": t.size, "file": t.rel,
                "liked": liked.contains(&t.rel),
            });
            if let Some(p) = st.plays.get(&t.rel) {
                v["plays"] = p.n.into();
                v["last"] = p.last.into();
            }
            if let Some(x) = an.get(&t.rel) {
                v["lufs"] = x.lufs.into();
                v["peak"] = x.peak.into();
            }
            v
        })
        .collect();
    let id = |p: &String| Some(util::hash_id(p)).filter(|i| a.lib.get(i).is_some());
    let playlists: Vec<Value> = st
        .playlists
        .iter()
        .map(|p| json!({ "id": p.id, "name": p.name, "tracks": p.paths.iter().filter_map(id).collect::<Vec<_>>() }))
        .collect();
    let likes: Vec<String> = st.likes.iter().rev().filter_map(id).collect();
    Json(json!({ "tracks": tracks, "playlists": playlists, "likes": likes }))
}

#[derive(Deserialize)]
struct Like {
    id: String,
    liked: bool,
}
async fn like(State(a): S, Json(b): Json<Like>) -> R {
    let Some(t) = a.lib.get(&b.id) else { return err("Morceau introuvable") };
    a.store.lock().like(&t.rel, b.liked);
    a.emit("library", json!({}));
    ok()
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum PlAction {
    Create { name: String, #[serde(default)] tracks: Vec<String> },
    Rename { id: String, name: String },
    Delete { id: String },
    Add { id: String, tracks: Vec<String> },
    Remove { id: String, tracks: Vec<String> },
    Order { id: String, tracks: Vec<String> },
}
async fn playlists(State(a): S, Json(b): Json<PlAction>) -> R {
    let rels = |ids: Vec<String>| -> Vec<String> { ids.iter().filter_map(|i| a.lib.get(i)).map(|t| t.rel.clone()).collect() };
    let mut made = None;
    let done = {
        let mut st = a.store.lock();
        match b {
            PlAction::Create { name, tracks } => {
                let id = st.create(&name);
                let t = rels(tracks);
                st.edit(&id, |p| p.paths = t);
                made = Some(id);
                true
            }
            PlAction::Rename { id, name } => st.edit(&id, |p| {
                let n: String = name.trim().chars().take(80).collect();
                if !n.is_empty() {
                    p.name = n;
                }
            }),
            PlAction::Delete { id } => {
                let n = st.playlists.len();
                st.playlists.retain(|p| p.id != id);
                st.save();
                n != st.playlists.len()
            }
            PlAction::Add { id, tracks } => {
                let t = rels(tracks);
                st.edit(&id, |p| p.paths.extend(t))
            }
            PlAction::Remove { id, tracks } => {
                let t = rels(tracks);
                st.edit(&id, |p| p.paths.retain(|x| !t.contains(x)))
            }
            PlAction::Order { id, tracks } => {
                let t = rels(tracks);
                st.edit(&id, |p| {
                    // Un fichier momentanément absent garde sa place en fin de liste.
                    let lost: Vec<String> = p.paths.iter().filter(|x| !t.contains(x)).cloned().collect();
                    p.paths = t;
                    p.paths.extend(lost);
                })
            }
        }
    };
    if !done {
        return err("Cette playlist n'existe plus.");
    }
    a.emit("library", json!({}));
    Ok(Json(json!({ "ok": true, "id": made })))
}

async fn played(State(a): S, Path(id): Path<String>) -> R {
    if let Some(t) = a.lib.get(&id) {
        a.store.lock().played(&t.rel);
    }
    ok()
}

/* -------------------------------- médias --------------------------------- */

fn media_mime(ext: &str) -> &'static str {
    match ext {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "aac" => "audio/aac",
        "webm" => "audio/webm",
        "mp4" | "m4v" | "mov" => "video/mp4",
        _ => "audio/mp4",
    }
}

async fn media(State(a): S, Path(id): Path<String>, req: Request) -> Response {
    let Some((t, mut path)) = a.track_path(&id) else { return StatusCode::NOT_FOUND.into_response() };
    let mut ext = t.ext.as_str();
    if library::TRANSCODED.contains(&ext) {
        let out = a.dirs.cache.join(format!("{}-{:x}.m4a", t.id, t.mtime));
        if !out.is_file() {
            let Ok(ff) = a.ensure_ffmpeg().await else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
            let tmp = a.dirs.tmp.join(format!("{}.m4a", util::random_id("tc")));
            if crate::downloads::convert(&ff, &path, &tmp, "m4a", "").await.is_err() || std::fs::rename(&tmp, &out).is_err() {
                return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
            }
        }
        path = out;
        ext = "m4a";
    }
    let mime: mime_guess::Mime = media_mime(ext).parse().unwrap();
    match tower_http::services::ServeFile::new_with_mime(path, &mime).oneshot(req).await {
        Ok(r) => r.map(Body::new).into_response(),
        Err(e) => match e {},
    }
}

async fn cover(State(a): S, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some((t, path)) = a.track_path(&id) else { return StatusCode::NOT_FOUND.into_response() };
    let small = q.get("s").is_some_and(|s| s == "s");
    let thumb = a.dirs.cache.join(format!("{}-{:x}.jpg", t.id, t.mtime));
    let r = tokio::task::spawn_blocking(move || {
        if small {
            if let Ok(b) = std::fs::read(&thumb) {
                return Some(("image/jpeg".to_string(), b));
            }
        }
        let (mime, b) = library::cover_bytes(&path)?;
        if small {
            if let Ok(j) = tags::square_jpeg(&b, 192) {
                let _ = util::write_atomic(&thumb, &j);
                return Some(("image/jpeg".to_string(), j));
            }
        }
        Some((mime, b))
    })
    .await;
    match r {
        Ok(Some((mime, b))) => ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, max-age=2592000".into())], b).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn wave(State(a): S, Path(id): Path<String>) -> R {
    let x = a.analysis_of(&id).await?;
    Ok(Json(json!({ "wave": x.wave, "lufs": x.lufs, "peak": x.peak })))
}

/* -------------------------------- paroles -------------------------------- */

async fn get_lyrics(State(a): S, Path(id): Path<String>) -> R {
    let Some((_, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
    let l = tokio::task::spawn_blocking(move || lyrics::read(&p)).await?;
    let mut v = serde_json::to_value(l)?;
    v["whisper"] = a.whisper_ready().into();
    v["llm"] = a.settings.read().ai_enabled.into();
    Ok(Json(v))
}

#[derive(Deserialize)]
struct Find {
    source: String,
}
async fn find_lyrics(State(a): S, Path(id): Path<String>, Json(b): Json<Find>) -> R {
    let Some((t, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
    let found = match b.source.as_str() {
        "lrclib" => match lyrics::lrclib(&a.http, &t.title, &t.artist, t.duration).await? {
            Some(x) => {
                lyrics::save(&p, &x, None)?;
                true
            }
            None => false,
        },
        "whisper" => {
            a.transcribe(&id).await?;
            true
        }
        "llm" => {
            let x = lyrics::from_llm(&a, &t).await?;
            let m = a.settings.read().ai_model.clone();
            lyrics::save(&p, &x, Some(&m))?;
            true
        }
        _ => return err("source inconnue"),
    };
    Ok(Json(json!({ "found": found })))
}
async fn delete_lyrics(State(a): S, Path(id): Path<String>) -> R {
    let Some((_, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
    Ok(Json(json!({ "ok": lyrics::delete(&p)? })))
}

/* ---------------------------- modification ------------------------------- */

#[derive(Deserialize)]
struct EditReq {
    title: String,
    artist: String,
    album: String,
    year: u32,
}
async fn edit_track(State(a): S, Path(id): Path<String>, Json(b): Json<EditReq>) -> R {
    let Some((_, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
    let e = tags::Edit { title: Some(b.title), artist: Some(b.artist), album: Some(b.album), year: Some(b.year), ..Default::default() };
    tokio::task::spawn_blocking(move || tags::write(&p, &e)).await??;
    a.rescan_async().await;
    ok()
}

/// Corps vide : cherche la pochette sur Internet ; sinon, image fournie.
async fn set_cover(State(a): S, Path(id): Path<String>, body: Bytes) -> R {
    let Some((t, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
    let raw = if body.is_empty() {
        let mut url = a.itunes_cover(&t.title, &t.artist, t.duration as u32).await;
        if url.is_none() {
            let w = yt::Wanted { title: t.title.clone(), artist: t.artist.clone(), album: t.album.clone(), duration: t.duration as u32 };
            url = yt::best_match(&a.http, &w).await?.filter(|h| h.song).map(|h| h.cover);
        }
        let Some(url) = url else { return err("Aucune pochette trouvée pour ce morceau.") };
        a.http.get(url).timeout(Duration::from_secs(15)).send().await?.error_for_status()?.bytes().await?
    } else {
        body
    };
    let Some(j) = a.cover_jpeg(raw.to_vec()).await else { return err("Cette image est illisible.") };
    tokio::task::spawn_blocking(move || tags::write(&p, &tags::Edit { cover: Some(j), ..Default::default() })).await??;
    a.rescan_async().await;
    ok()
}

async fn delete_track(State(a): S, Path(id): Path<String>) -> R {
    let Some((_, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        trash::delete(&p)?;
        let _ = lyrics::delete(&p);
        Ok(())
    })
    .await??;
    a.rescan_async().await;
    ok()
}

async fn reveal(State(a): S, Path(id): Path<String>) -> R {
    let mut c = std::process::Command::new("explorer.exe");
    if id == "music" {
        c.arg(a.music_dir());
    } else {
        let Some((_, p)) = a.track_path(&id) else { return err("Morceau introuvable") };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Un nom de fichier Windows ne peut pas contenir de guillemet.
            c.raw_arg(format!("/select,\"{}\"", p.display().to_string().replace('/', "\\")));
        }
    }
    c.spawn()?;
    ok()
}

/* ----------------------------- téléchargements --------------------------- */

async fn search(State(a): S, Query(q): Query<HashMap<String, String>>) -> R {
    let s = q.get("q").map(|s| s.trim()).unwrap_or("");
    if s.is_empty() {
        return Ok(Json(json!({ "songs": [], "videos": [] })));
    }
    let (songs, videos) = tokio::join!(yt::songs(&a.http, s), yt::videos(&a.http, s));
    if let (Err(e), Err(_)) = (&songs, &videos) {
        return err(&format!("{e:#}"));
    }
    Ok(Json(json!({ "songs": songs.unwrap_or_default(), "videos": videos.unwrap_or_default() })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Enqueue {
    items: Vec<yt::Hit>,
    /// Crée une playlist de ce nom et y range les morceaux.
    new_playlist: Option<String>,
    playlist: Option<String>,
}
async fn enqueue(State(a): S, Json(b): Json<Enqueue>) -> R {
    let pl = match b.new_playlist.filter(|n| !n.trim().is_empty()) {
        Some(n) => {
            let id = a.store.lock().create(&n);
            a.emit("library", json!({}));
            Some(id)
        }
        None => b.playlist,
    };
    let n = a.enqueue(b.items, pl);
    Ok(Json(json!({ "added": n })))
}
async fn downloads(State(a): S) -> Json<Value> {
    Json(a.downloads_json())
}
#[derive(Deserialize)]
struct DlAction {
    action: String,
    id: Option<String>,
}
async fn downloads_action(State(a): S, Json(b): Json<DlAction>) -> R {
    match b.action.as_str() {
        "retry" => a.retry_downloads(b.id.as_deref()),
        "remove" if b.id.is_some() => a.remove_downloads(b.id.as_deref()),
        "clear" => a.remove_downloads(None),
        "cancel" => a.cancel_queued(),
        _ => return err("action inconnue"),
    }
    ok()
}
#[derive(Deserialize)]
struct Text {
    text: String,
}
async fn import_resolve(State(a): S, Json(b): Json<Text>) -> R {
    Ok(Json(serde_json::to_value(a.resolve_import(&b.text).await?)?))
}

/* -------------------------------- réglages ------------------------------- */

async fn get_settings(State(a): S) -> Json<Value> {
    let s = a.settings.read().clone();
    let mut v = serde_json::to_value(&s).unwrap_or_default();
    v.as_object_mut().map(|o| o.remove("phoneToken"));
    v["version"] = env!("CARGO_PKG_VERSION").into();
    v["phone"] = a.phone_info();
    Json(v)
}

async fn set_settings(State(a): S, Json(b): Json<HashMap<String, Value>>) -> R {
    let (before, after) = {
        let mut s = a.settings.write();
        let before = s.clone();
        let mut v = serde_json::to_value(&*s)?;
        for (k, x) in b {
            // Le dossier passe par le sélecteur, le jeton n'est jamais fourni par la page.
            if k != "musicDir" && k != "phoneToken" && v.get(&k).is_some() {
                v[k] = x;
            }
        }
        let new: crate::config::Settings = serde_json::from_value(v)?;
        if !["m4a", "mp3", "opus"].contains(&new.format.as_str()) {
            return err("format inconnu");
        }
        *s = new.clone();
        (before, new)
    };
    after.save(&a.dirs);
    if before.phone_enabled != after.phone_enabled {
        a.set_phone(after.phone_enabled).await?;
    }
    Ok(get_settings(State(a)).await)
}

async fn pick_folder(State(a): S) -> R {
    use tauri_plugin_dialog::DialogExt;
    let Some(h) = a.handle.get().cloned() else { return err("indisponible sans fenêtre") };
    let cur = a.music_dir();
    let p = tokio::task::spawn_blocking(move || h.dialog().file().set_directory(cur).blocking_pick_folder()).await?;
    let Some(p) = p.and_then(|p| p.into_path().ok()) else { return Ok(Json(json!({ "path": null }))) };
    Ok(Json(json!({ "path": p })))
}

#[derive(Deserialize)]
struct PathReq {
    path: std::path::PathBuf,
}
async fn set_music_dir(State(a): S, Json(b): Json<PathReq>) -> R {
    if !b.path.is_dir() {
        return err("Ce dossier n'existe pas.");
    }
    a.settings.write().music_dir = b.path;
    a.settings.read().save(&a.dirs);
    a.watch();
    a.rescan_async().await;
    ok()
}
async fn import_legacy(State(a): S, Json(b): Json<PathReq>) -> R {
    Ok(Json(serde_json::to_value(a.import_legacy(&b.path).await?)?))
}

async fn new_phone_token(State(a): S) -> R {
    a.settings.write().phone_token = format!("{:032x}", rand::random::<u128>());
    a.settings.read().save(&a.dirs);
    Ok(Json(a.phone_info()))
}

async fn tools_info(State(a): S) -> Json<Value> {
    Json(a.tool_versions().await)
}
async fn tools_update(State(a): S) -> R {
    a.ensure_ytdlp(true).await?;
    a.ensure_ffmpeg().await?;
    Ok(Json(a.tool_versions().await))
}
async fn set_cookies(State(a): S, Json(b): Json<Text>) -> R {
    if b.text.trim().is_empty() {
        let _ = std::fs::remove_file(a.cookie_file());
    } else {
        a.save_cookies(&b.text)?;
    }
    ok()
}

#[derive(Deserialize)]
struct WhisperReq {
    kind: String,
    id: String,
    #[serde(default)]
    remove: bool,
}
async fn whisper_status(State(a): S) -> Json<Value> {
    Json(a.whisper_status().await)
}
async fn whisper_manage(State(a): S, Json(b): Json<WhisperReq>) -> R {
    if b.remove {
        a.remove_whisper(&b.kind, &b.id)?;
    } else {
        a.install_whisper(&b.kind, &b.id).await?;
    }
    ok()
}

/* --------------------------------- Discord ------------------------------- */

#[derive(Deserialize, Default)]
#[serde(default)]
struct DiscordReq {
    token: String,
    channel: String,
    id: String,
    at: f64,
}
async fn discord(State(a): S, Path(action): Path<String>, Json(b): Json<DiscordReq>) -> R {
    let d = &a.discord;
    Ok(Json(match action.as_str() {
        "status" => serde_json::to_value(d.status().await)?,
        "start" => serde_json::to_value(d.start(&b.token).await?)?,
        "stop" => {
            d.stop().await;
            serde_json::to_value(d.status().await)?
        }
        "channels" => serde_json::to_value(d.channels().await)?,
        "join" => serde_json::to_value(d.join(&b.channel).await?)?,
        "play" => {
            a.discord_play(&b.id, b.at).await?;
            json!({ "ok": true })
        }
        "pause" | "resume" => {
            d.pause(action == "pause").await;
            json!({ "ok": true })
        }
        _ => return err("action inconnue"),
    }))
}

/* --------------------------------- divers -------------------------------- */

#[derive(Deserialize)]
struct Now {
    title: String,
}
async fn now_playing(State(a): S, Json(b): Json<Now>) -> R {
    a.show_now_playing(&b.title);
    ok()
}

async fn events(State(a): S) -> impl IntoResponse {
    let s = tokio_stream::wrappers::BroadcastStream::new(a.events.subscribe())
        .filter_map(|m| async { m.ok() })
        .map(|(k, v)| Ok::<_, std::convert::Infallible>(Event::default().event(k).data(v)));
    Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}

/// Ce que le téléphone peut faire : écouter, ranger, télécharger.
fn shared() -> Router<Arc<App>> {
    Router::new()
        .route("/", get(|| async { asset("index.html") }))
        .route("/ui/{*path}", get(ui))
        .route("/api/library", get(get_library))
        .route("/api/events", get(events))
        .route("/api/like", post(like))
        .route("/api/playlists", post(playlists))
        .route("/api/played/{id}", post(played))
        .route("/api/wave/{id}", get(wave))
        .route("/api/lyrics/{id}", get(get_lyrics).post(find_lyrics).delete(delete_lyrics))
        .route("/api/search", get(search))
        .route("/api/downloads", get(downloads).post(enqueue))
        .route("/api/downloads/action", post(downloads_action))
        .route("/api/import", post(import_resolve))
        .route("/media/{id}", get(media))
        .route("/cover/{id}", get(cover))
}

/// Réservé à la fenêtre du PC.
fn desktop_only() -> Router<Arc<App>> {
    Router::new()
        .route("/api/track/{id}", post(edit_track).delete(delete_track))
        .route("/api/track/{id}/cover", post(set_cover))
        .route("/api/reveal/{id}", post(reveal))
        .route("/api/settings", get(get_settings).post(set_settings))
        .route("/api/pick-folder", post(pick_folder))
        .route("/api/music-dir", post(set_music_dir))
        .route("/api/legacy", post(import_legacy))
        .route("/api/phone/renew", post(new_phone_token))
        .route("/api/tools", get(tools_info).post(tools_update))
        .route("/api/cookies", post(set_cookies))
        .route("/api/whisper", get(whisper_status).post(whisper_manage))
        .route("/api/discord/{action}", post(discord))
        .route("/api/now", post(now_playing))
}

/// Un site web quelconque ne doit pas pouvoir piloter l'appli : l'en-tête
/// maison oblige le navigateur à demander une autorisation qu'on n'accorde pas.
fn forged(req: &Request) -> bool {
    !matches!(*req.method(), Method::GET | Method::HEAD) && !req.headers().contains_key("x-spotafy")
}

async fn guard_local(State(a): S, req: Request, next: Next) -> Response {
    let port = a.port.load(std::sync::atomic::Ordering::Relaxed);
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if (host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}")) || forged(&req) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

fn cookie_ok(h: &HeaderMap, token: &str) -> bool {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|c| c.to_str().ok())
        .flat_map(|c| c.split(';'))
        .any(|c| c.trim().strip_prefix("spotafy=").is_some_and(|v| v == token))
}

async fn guard_phone(State(a): S, req: Request, next: Next) -> Response {
    let token = a.settings.read().phone_token.clone();
    let key = req.uri().query().unwrap_or("").split('&').find_map(|p| p.strip_prefix("k=")).map(str::to_string);
    if key.as_deref() == Some(token.as_str()) && req.uri().path() == "/" {
        let c = format!("spotafy={token}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax");
        return ([(header::SET_COOKIE, c)], Redirect::to("/")).into_response();
    }
    if !cookie_ok(req.headers(), &token) || forged(&req) {
        let page = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'><title>Spotafy</title>\
            <body style='font:17px/1.5 system-ui;background:#141517;color:#eee;padding:15vh 24px;max-width:30em;margin:auto'>\
            <h1>Scanne le QR code</h1><p>Dans Spotafy sur ton PC : Réglages, puis Téléphone.</p>";
        return (StatusCode::UNAUTHORIZED, axum::response::Html(page)).into_response();
    }
    next.run(req).await
}

/// Le raccourci d'écran d'accueil garde l'accès : il s'ouvre avec la clé.
async fn manifest(State(a): S) -> Response {
    let t = a.settings.read().phone_token.clone();
    let v = json!({ "name": "Spotafy", "short_name": "Spotafy", "display": "standalone", "start_url": format!("/?k={t}"),
        "background_color": "#141517", "theme_color": "#141517",
        "icons": [{ "src": "/ui/icon-512.png", "sizes": "512x512", "type": "image/png" }] });
    ([(header::CONTENT_TYPE, "application/manifest+json")], v.to_string()).into_response()
}

pub fn local_router(app: Arc<App>) -> Router {
    shared()
        .merge(desktop_only())
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), guard_local))
        .with_state(app)
}

pub fn phone_router(app: Arc<App>) -> Router {
    shared()
        .route("/manifest.webmanifest", get(manifest))
        .layer(middleware::from_fn_with_state(app.clone(), guard_phone))
        .with_state(app)
}

impl App {
    /// Ouvre ou ferme l'accès depuis le réseau local.
    pub async fn set_phone(self: &Arc<Self>, on: bool) -> anyhow::Result<()> {
        if let Some((_, h)) = self.phone.lock().take() {
            h.abort();
        }
        if !on {
            return Ok(());
        }
        for port in 3000..3010u16 {
            if let Ok(l) = tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
                let r = phone_router(self.clone());
                let h = tokio::spawn(async move {
                    let _ = axum::serve(l, r).await;
                });
                *self.phone.lock() = Some((port, h));
                return Ok(());
            }
        }
        anyhow::bail!("Aucun port libre entre 3000 et 3009.")
    }

    pub fn phone_info(&self) -> Value {
        let Some(port) = self.phone.lock().as_ref().map(|p| p.0) else { return Value::Null };
        let Ok(ip) = local_ip_address::local_ip() else { return json!({ "error": "Aucun réseau détecté." }) };
        let url = format!("http://{ip}:{port}/?k={}", self.settings.read().phone_token);
        let qr = qrcode::QrCode::new(&url)
            .map(|q| q.render::<qrcode::render::svg::Color>().min_dimensions(220, 220).build())
            .unwrap_or_default();
        json!({ "url": url, "address": format!("{ip}:{port}"), "qr": qr })
    }
}
