//! Spotafy : lecteur de musique local.

mod analysis;
mod config;
mod discord;
mod downloads;
mod import;
mod legacy;
mod library;
mod lyrics;
mod server;
mod store;
mod tags;
mod tools;
mod util;
mod whisper;
mod yt;

use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicU16, Ordering},
    Arc, OnceLock,
};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

pub struct App {
    dirs: config::Dirs,
    settings: RwLock<config::Settings>,
    lib: library::Library,
    store: Mutex<store::Store>,
    analysis: Mutex<analysis::Cache>,
    analysis_wake: tokio::sync::Notify,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    dl: downloads::Downloads,
    http: reqwest::Client,
    events: tokio::sync::broadcast::Sender<(&'static str, String)>,
    tools_lock: tokio::sync::Mutex<()>,
    tool_pct: Mutex<(String, u32)>,
    whisper_lock: tokio::sync::Mutex<()>,
    discord: discord::Discord,
    phone: Mutex<Option<(u16, tokio::task::JoinHandle<()>)>>,
    port: AtomicU16,
    handle: OnceLock<AppHandle>,
}

impl App {
    fn new() -> Arc<Self> {
        let dirs = config::Dirs::resolve();
        let settings = config::Settings::load(&dirs);
        settings.save(&dirs);
        let a = App {
            store: Mutex::new(store::Store::load(dirs.data.join("library.json"))),
            analysis: Mutex::new(analysis::load(&dirs.data.join("analysis.json"))),
            lib: library::Library::default(),
            settings: RwLock::new(settings),
            analysis_wake: tokio::sync::Notify::new(),
            watcher: Mutex::new(None),
            dl: downloads::Downloads::default(),
            http: reqwest::Client::builder()
                .user_agent(concat!("Spotafy/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .expect("client HTTP"),
            events: tokio::sync::broadcast::channel(256).0,
            tools_lock: tokio::sync::Mutex::new(()),
            tool_pct: Mutex::default(),
            whisper_lock: tokio::sync::Mutex::new(()),
            discord: discord::Discord::default(),
            phone: Mutex::new(None),
            port: AtomicU16::new(0),
            handle: OnceLock::new(),
            dirs,
        };
        a.lib.load_index(&a.dirs.data.join("index.json"), &a.music_dir());
        a.load_downloads();
        Arc::new(a)
    }

    fn emit(&self, kind: &'static str, v: Value) {
        let _ = self.events.send((kind, v.to_string()));
    }

    fn show_now_playing(&self, title: &str) {
        let Some(h) = self.handle.get() else { return };
        let t = if title.is_empty() { "Spotafy" } else { title };
        if let Some(w) = h.get_webview_window("main") {
            let _ = w.set_title(t);
        }
        if let Some(tray) = h.tray_by_id("tray") {
            // Windows tronque les infobulles à 127 caractères.
            let _ = tray.set_tooltip(Some(t.chars().take(120).collect::<String>()));
        }
    }

    /// Démarre le serveur local et les tâches de fond. Renvoie le port.
    async fn start(self: &Arc<Self>) -> std::io::Result<u16> {
        let base: u16 = std::env::var("SPOTAFY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47832);
        let mut listener = None;
        for p in base..base.saturating_add(20) {
            if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", p)).await {
                listener = Some(l);
                break;
            }
        }
        let l = match listener {
            Some(l) => l,
            None => tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?,
        };
        let port = l.local_addr()?.port();
        self.port.store(port, Ordering::Relaxed);
        let r = server::local_router(self.clone());
        tokio::spawn(async move { axum::serve(l, r).await });

        self.watch();
        let a = self.clone();
        tokio::spawn(async move {
            a.rescan_async().await;
            a.start_downloads();
            a.clone().analysis_loop().await;
        });
        if self.settings.read().phone_enabled {
            if let Err(e) = self.set_phone(true).await {
                eprintln!("accès téléphone : {e:#}");
            }
        }
        Ok(port)
    }
}

fn show(h: &AppHandle) {
    if let Some(w) = h.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Barre de titre de la même couleur que l'interface (Windows 11).
#[cfg(windows)]
fn tint_title_bar(w: &tauri::WebviewWindow) {
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR};
    let Ok(h) = w.hwnd() else { return };
    let color: u32 = 0x0017_1514; // 0x00BBGGRR de #141517
    for attr in [DWMWA_CAPTION_COLOR, DWMWA_BORDER_COLOR] {
        // SAFETY : fenêtre valide, pointeur et taille correspondent au u32 attendu.
        let _ = unsafe { DwmSetWindowAttribute(windows::Win32::Foundation::HWND(h.0), attr, std::ptr::from_ref(&color).cast(), 4) };
    }
}

fn setup(app: &mut tauri::App, state: &Arc<App>, port: u16) -> tauri::Result<()> {
    let h = app.handle().clone();
    let _ = state.handle.set(h.clone());

    let url = format!("http://127.0.0.1:{port}/").parse().expect("url locale");
    let w = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
        .title("Spotafy")
        .inner_size(1320.0, 860.0)
        .min_inner_size(400.0, 560.0)
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::webview::Color(20, 21, 23, 255))
        .disable_drag_drop_handler()
        // La musique doit continuer à s'enchaîner fenêtre réduite ou masquée.
        .additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
             --autoplay-policy=no-user-gesture-required --disable-background-timer-throttling \
             --disable-backgrounding-occluded-windows --disable-renderer-backgrounding",
        )
        .on_navigation(move |u| u.host_str() == Some("127.0.0.1") && u.port() == Some(port))
        .on_new_window(|u, _| {
            // Liens d'aide : dans le vrai navigateur.
            if u.scheme() == "https" {
                let _ = util::std_command("rundll32").args(["url.dll,FileProtocolHandler", u.as_str()]).spawn();
            }
            tauri::webview::NewWindowResponse::Deny
        })
        .build()?;
    #[cfg(windows)]
    tint_title_bar(&w);
    let (st, win) = (state.clone(), w.clone());
    w.on_window_event(move |e| {
        if let WindowEvent::CloseRequested { api, .. } = e {
            if st.settings.read().close_to_tray {
                api.prevent_close();
                let _ = win.hide();
            }
        }
    });

    let item = |id: &str, t: &str| MenuItem::with_id(app, id, t, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("open", "Ouvrir Spotafy")?,
            &PredefinedMenuItem::separator(app)?,
            &item("toggle", "Lecture / Pause")?,
            &item("next", "Suivant")?,
            &item("prev", "Précédent")?,
            &PredefinedMenuItem::separator(app)?,
            &item("quit", "Quitter")?,
        ],
    )?;
    let st = state.clone();
    let mut tray = TrayIconBuilder::with_id("tray").tooltip("Spotafy").menu(&menu).show_menu_on_left_click(false);
    if let Some(i) = app.default_window_icon() {
        tray = tray.icon(i.clone());
    }
    tray.on_menu_event(move |h, e| match e.id.as_ref() {
        "open" => show(h),
        "quit" => h.exit(0),
        cmd => st.emit("cmd", json!({ "cmd": cmd })),
    })
    .on_tray_icon_event(|t, e| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            show(t.app_handle());
        }
    })
    .build(app)?;
    Ok(())
}

pub fn run() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
    let headless = std::env::args().any(|a| a == "--headless");
    if headless {
        rt.block_on(async {
            let a = App::new();
            let port = a.start().await.expect("serveur local");
            println!("http://127.0.0.1:{port}/");
            let _ = tokio::signal::ctrl_c().await;
        });
        return;
    }
    tauri::async_runtime::set(rt.handle().clone());
    use tauri_plugin_window_state::StateFlags;
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|h, _, _| show(h)))
        .plugin(tauri_plugin_window_state::Builder::default().with_state_flags(StateFlags::all() & !StateFlags::VISIBLE).build())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            // Créé ici, après le contrôle d'instance unique : un second lancement
            // ne touche ni aux fichiers ni au port.
            let (state, port) = rt.block_on(async {
                let s = App::new();
                let p = s.start().await;
                (s, p)
            });
            app.manage(rt);
            setup(app, &state, port?)?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("démarrage de Spotafy");
}
