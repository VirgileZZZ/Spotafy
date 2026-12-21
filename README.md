# Spotafy

A music player for Windows, written in Rust. It plays the files in your **Music** folder, finds and downloads what is missing, shows synced lyrics, and evens out the volume between tracks.

The seek bar is the real waveform of the song, and the accent colour comes from its cover.

Version 2 is a full rewrite of the original Node.js server. The old code is still in the git history.

## What it does

**Library**
- Reads the Windows Music folder (or any folder you pick) and follows changes live: drop a file in, it shows up.
- MP3, M4A, FLAC, OGG, Opus, WAV, AAC, WMA, plus the sound of MP4, WebM, MKV and MOV.
- Songs, albums, artists, folders, favourites, recently added, most played, playlists.
- Edit title, artist, album, year and cover. Changes are written into the files. Deleted songs go to the Recycle Bin.

**Playback**
- Gapless, or crossfade up to 12 seconds.
- Same perceived volume everywhere: loudness is measured with EBU R128 and played at -14 LUFS, with a limiter.
- 7-band equaliser with presets.
- Queue, shuffle, repeat, media keys, tray icon, and it resumes where you stopped.

**Adding music**
- Search by title or artist, then download in one click.
- Paste a Spotify or YouTube link, a playlist, or a plain `Artist - Title` list. Songs you already own are skipped.
- Files land in your Music folder as M4A without re-encoding, with tags, cover and lyrics. MP3 and Opus are available too.
- yt-dlp, Deno and ffmpeg are fetched by the app if they are missing, and yt-dlp is kept up to date.

**Lyrics**
- Synced lyrics from [LRCLIB](https://lrclib.net). Click a line to jump to it.
- If nobody has written them, Spotafy can transcribe the voice on your PC with whisper.cpp (NVIDIA GPU or CPU).

**Phone**
- Turn on phone access in the settings and scan the QR code. Same Wi-Fi only, protected by a private key you can revoke.

**Discord**
- Optional bot that plays your music in a voice channel.

## Install

Download **[Spotafy_2.0.0_x64-setup.exe](https://github.com/VirgileZZZ/Spotafy/releases/latest)** and run it. Windows 10 or 11, 64-bit. No administrator rights needed.

The installer is not signed, so Windows may show a blue "Windows protected your PC" screen. Click **More info**, then **Run anyway**. If you would rather not, build it yourself (see below).

The interface is in French.

Coming from version 1? **Settings → Music → Previous version of Spotafy**, then pick the old folder. Songs are copied, and playlists, favourites and lyrics come along. Nothing is removed from the old folder.

## Build

Requires [Rust](https://rustup.rs) with the MSVC toolchain, CMake (for the Opus codec) and the Tauri CLI.

```bash
cargo install tauri-cli --locked
cd src-tauri
cargo tauri dev      # run
cargo test --lib     # tests
cargo tauri build    # installer in target/release/bundle/nsis
```

## Shortcuts

| Key | Action |
|---|---|
| `Space` | Play / pause |
| `←` `→` | Back / forward 5 s |
| `Ctrl` + `←` `→` | Previous / next |
| `↑` `↓` | Volume |
| `Ctrl` + `F` | Filter the list |
| `Ctrl` + `K` | Search online |
| `L` `S` `R` `M` | Like, shuffle, repeat, mute |
| `P` `Q` | Lyrics, now playing |
| `Ctrl` / `Shift` + click | Select several songs |

## How it is built

```
src-tauri/src/
  lib.rs        window, tray, startup
  server.rs     HTTP API, media streaming, phone access
  library.rs    scan and live index       store.rs      playlists, likes, plays
  tags.rs       tags and covers           analysis.rs   loudness and waveform
  yt.rs         online search             import.rs     Spotify / YouTube / text lists
  downloads.rs  download queue            tools.rs      yt-dlp, Deno, ffmpeg
  lyrics.rs     LRCLIB, .lrc files        whisper.rs    local transcription
  legacy.rs     import from version 1     discord.rs    voice bot
ui/             interface: plain HTML, CSS and JavaScript modules, no build step
```

The window ([Tauri](https://tauri.app), WebView2) talks to a small [axum](https://github.com/tokio-rs/axum) server bound to `127.0.0.1`. The phone uses the same interface through a second listener that only exists while phone access is on.

| Data | Location |
|---|---|
| Music, `.lrc` files | your Music folder |
| Playlists, favourites, settings | `%APPDATA%\com.virgilezzz.spotafy` |
| Cache, yt-dlp, whisper models | `%LOCALAPPDATA%\com.virgilezzz.spotafy` |

## Privacy

No account, no telemetry. Spotafy goes online only to search, download, fetch covers and lyrics, update its tools, or connect your Discord bot. The Discord token is never written to disk by the engine, and YouTube cookies, if you import them, stay on your PC.

## Notes

For personal use. Only download what you are allowed to. Not affiliated with Spotify, YouTube or Discord.

Fonts: Bricolage Grotesque and Hanken Grotesk (SIL OFL). Icons: [Lucide](https://lucide.dev) (ISC).
