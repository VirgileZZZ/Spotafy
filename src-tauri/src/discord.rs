//! Diffusion dans un salon vocal Discord (serenity + songbird).

use crate::{util, App};
use anyhow::{bail, Context as _, Result};
use serde::Serialize;
use serenity::{
    all::{ChannelType, Client, Context, EventHandler, GatewayIntents, GuildId, Ready},
    async_trait,
    cache::Cache,
};
use songbird::{
    input::{core::io::ReadOnlySource, ChildContainer, Input, RawAdapter},
    tracks::TrackHandle,
    SerenityInit, Songbird,
};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::sync::{oneshot, Mutex};

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub online: bool,
    pub user: String,
    pub channel: Option<String>,
    pub channel_name: String,
}

#[derive(Default)]
pub struct Discord {
    inner: Mutex<Option<Session>>,
}

struct Session {
    status: Status,
    cache: Arc<Cache>,
    voice: Arc<Songbird>,
    shards: Arc<serenity::all::ShardManager>,
    guild: Option<GuildId>,
    track: Option<TrackHandle>,
}

struct Handler(parking_lot::Mutex<Option<oneshot::Sender<String>>>);

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, _: Context, r: Ready) {
        if let Some(tx) = self.0.lock().take() {
            let _ = tx.send(r.user.name.clone());
        }
    }
}

#[derive(Serialize)]
pub struct Channel {
    id: String,
    name: String,
    guild: String,
}

impl Discord {
    pub async fn status(&self) -> Status {
        self.inner.lock().await.as_ref().map(|s| s.status.clone()).unwrap_or_default()
    }

    pub async fn start(&self, token: &str) -> Result<Status> {
        self.stop().await;
        let token = token.trim();
        if token.len() < 40 {
            bail!("Ce token est incomplet.");
        }
        let (tx, rx) = oneshot::channel();
        let voice = Songbird::serenity();
        let mut client = Client::builder(token, GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES)
            .event_handler(Handler(parking_lot::Mutex::new(Some(tx))))
            .register_songbird_with(voice.clone())
            .await
            .context("Discord refuse ce token")?;
        let (cache, shards) = (client.cache.clone(), client.shard_manager.clone());
        let run = tokio::spawn(async move { client.start().await });
        let user = tokio::select! {
            u = rx => u.context("connexion interrompue")?,
            r = run => match r {
                Ok(Err(e)) => bail!("Discord refuse la connexion : {e}"),
                _ => bail!("Discord a fermé la connexion."),
            },
            () = tokio::time::sleep(Duration::from_secs(20)) => {
                shards.shutdown_all().await;
                bail!("Discord ne répond pas.");
            }
        };
        let status = Status { online: true, user, ..Status::default() };
        *self.inner.lock().await = Some(Session { status: status.clone(), cache, voice, shards, guild: None, track: None });
        Ok(status)
    }

    pub async fn stop(&self) {
        if let Some(s) = self.inner.lock().await.take() {
            if let Some(g) = s.guild {
                let _ = s.voice.remove(g).await;
            }
            s.shards.shutdown_all().await;
        }
    }

    pub async fn channels(&self) -> Vec<Channel> {
        let g = self.inner.lock().await;
        let Some(s) = g.as_ref() else { return vec![] };
        let mut out = vec![];
        for id in s.cache.guilds() {
            let Some(g) = s.cache.guild(id) else { continue };
            let mut ch: Vec<_> = g.channels.values().filter(|c| c.kind == ChannelType::Voice).collect();
            ch.sort_by_key(|c| c.position);
            out.extend(ch.into_iter().map(|c| Channel { id: format!("{}:{}", id, c.id), name: c.name.clone(), guild: g.name.clone() }));
        }
        out
    }

    pub async fn join(&self, target: &str) -> Result<Status> {
        let (g, c) = target.split_once(':').context("salon invalide")?;
        let (g, c): (std::num::NonZeroU64, std::num::NonZeroU64) = (g.parse()?, c.parse()?);
        let (gid, cid) = (GuildId::from(g), serenity::all::ChannelId::from(c));
        let mut l = self.inner.lock().await;
        let s = l.as_mut().context("Le bot n'est pas connecté.")?;
        if let Some(old) = s.guild.filter(|o| *o != gid) {
            let _ = s.voice.remove(old).await;
        }
        s.voice.join(gid, cid).await.context("Impossible de rejoindre ce salon (permissions « Se connecter » et « Parler » ?)")?;
        s.guild = Some(gid);
        s.status.channel = Some(target.to_string());
        s.status.channel_name =
            s.cache.guild(gid).and_then(|g| g.channels.get(&cid).map(|c| c.name.clone())).unwrap_or_default();
        Ok(s.status.clone())
    }

    /// Joue un fichier à partir de `at` secondes.
    pub async fn play(&self, ffmpeg: &std::path::Path, file: &std::path::Path, at: f64) -> Result<()> {
        let mut l = self.inner.lock().await;
        let s = l.as_mut().context("Le bot n'est pas connecté.")?;
        let call = s.guild.and_then(|g| s.voice.get(g)).context("Choisis d'abord un salon vocal.")?;
        let child = util::std_command(ffmpeg)
            .args(["-v", "error", "-nostdin", "-ss", &format!("{at:.2}"), "-i"])
            .arg(file)
            .args(["-map", "0:a:0", "-f", "f32le", "-ar", "48000", "-ac", "2", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let src = RawAdapter::new(ReadOnlySource::new(ChildContainer::from(child)), 48000, 2);
        s.track = Some(call.lock().await.play_only_input(Input::from(src)));
        Ok(())
    }

    pub async fn pause(&self, paused: bool) {
        if let Some(t) = self.inner.lock().await.as_ref().and_then(|s| s.track.as_ref()) {
            let _ = if paused { t.pause() } else { t.play() };
        }
    }
}

impl App {
    pub async fn discord_play(&self, id: &str, at: f64) -> Result<()> {
        let (_, p) = self.track_path(id).context("Morceau introuvable")?;
        let ff = self.ffmpeg().context("ffmpeg n'est pas installé")?;
        self.discord.play(&ff, &p, at).await
    }
}
