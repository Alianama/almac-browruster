use crate::{lookalike, store, vault};
use rust_embed::RustEmbed;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event_loop::{EventLoop, EventLoopProxy};
use tao::window::{Theme, Window, WindowBuilder};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder};

#[cfg(target_os = "macos")]
use wry::{WebViewBuilderExtDarwin, WebViewExtDarwin, WebViewExtMacOS};

// the pixel UI (ui/, from Almac Browser) and the Silkscreen font, embedded in the binary
#[derive(RustEmbed)]
#[folder = "."]
#[include = "ui/*"]
#[include = "ui/panels/*"]
#[include = "fonts/silkscreen/*"]
#[include = "fonts/silkscreen/files/*"]
#[include = "RELEASE_NOTES.md"]
struct Assets;

const UI_SHIM: &str = include_str!("js/ui-shim.js");
const PAGE_JS: &str = include_str!("js/page.js");
const YOUTUBE_JS: &str = include_str!("js/youtube.js");
const PW_PRELOAD: &str = include_str!("js/password-preload.js");

const SIDEBAR: f64 = 248.0;
const SIDEBAR_MIN: f64 = 236.0;
const SIDEBAR_MAX: f64 = 420.0;
const PAGE_MIN: f64 = 360.0;
const GAP: f64 = 10.0;
const BAR_H: f64 = 24.0;
const HISTORY_MAX: usize = 20000;
const ZOOM_STEPS: [f64; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
const TG_COLORS: [&str; 7] = ["#41a6f6", "#ffc93c", "#ff6b7a", "#7eebd3", "#a7f070", "#b07cff", "#ff9f43"];
const TAB_PAGES: [(&str, &str); 6] = [("downloads", "Downloads"), ("history", "History"), ("bookmarks", "Bookmarks"), ("passwords", "Passwords"), ("extensions", "Extensions"), ("settings", "Settings")];
const INTERNAL_PAGES: [&str; 9] = ["settings", "history", "bookmarks", "downloads", "extensions", "passwords", "newtab", "version", "about"];
const ENGINES: [(&str, &str, &str, &str, &str); 6] = [
    ("google", "Google", "https://www.google.com/search?q=", "https://www.google.com", "https://suggestqueries.google.com/complete/search?client=chrome&ie=utf-8&oe=utf-8&q="),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q=", "https://duckduckgo.com", "https://duckduckgo.com/ac/?type=list&q="),
    ("bing", "Bing", "https://www.bing.com/search?q=", "https://www.bing.com", "https://api.bing.com/osjson.aspx?query="),
    ("brave", "Brave Search", "https://search.brave.com/search?q=", "https://search.brave.com", "https://search.brave.com/api/suggest?q="),
    ("startpage", "Startpage", "https://www.startpage.com/do/search?q=", "https://www.startpage.com", ""),
    ("ecosia", "Ecosia", "https://www.ecosia.org/search?q=", "https://www.ecosia.org", "https://ac.ecosia.org/autocomplete?type=list&q="),
];
const SKINS: [(&str, &str); 8] = [("classic", ""), ("pastel", "light"), ("midnight", "dark"), ("horror", "dark"), ("gaming", "dark"), ("gameboy", "light"), ("terminal", "dark"), ("synthwave", "dark")];
const TRACKING: [&str; 14] = ["fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "mc_cid", "mc_eid", "igshid", "yclid", "_hsenc", "_hsmi", "mkt_tok", "twclid"];
const SHORTS_CSS: &str = "ytd-reel-shelf-renderer, ytd-rich-shelf-renderer[is-shorts], ytm-reel-shelf-renderer, a[title='Shorts'], ytd-guide-entry-renderer:has(a[title='Shorts']), ytd-mini-guide-entry-renderer[aria-label='Shorts'], yt-tab-shape[tab-title='Shorts'] { display: none !important; }";

pub enum Ev {
    Ui(String),
    Page(u64, PageEv),
    Reply(u64, Result<Value, String>),
    Menu(String),
    Rules(Vec<String>),
    Scriptlets(String),
    Shot(Option<Vec<u8>>, String, String), // PNG of the visible page, url, title
    ShotOpen, // floating screenshot thumbnail clicked
    Update(Value), // updater state change from its thread (merged into self.update)
    RulesReady,
    Toast(String),
    LoadFailed(usize, String, i64, String, Option<String>), // WKWebView pointer, url, NSURLError code, message, leaf cert fingerprint
}

pub enum PageEv {
    Title(String),
    Load(bool, String),
    Ipc(String, String),
    NewTab(String),
    DownloadStart(String, PathBuf),
    DownloadDone(String, bool),
    Crashed,
    External(String), // msteams:, zoommtg:, mailto:... the page wants another app
}

#[derive(Default)]
struct Tab {
    id: u64,
    profile_id: String,
    ws_id: String,
    url: String,
    title: String,
    favicon: Option<String>,
    last_active: f64,
    seen_at: f64,
    group: Option<String>,
    pinned: bool,
    pin_url: Option<String>,
    tg: Option<String>,
    container: Option<String>,
    awake: bool,
    opens: u64,
    view: Option<WebView>,
    load_start: f64,
    load_error: Option<Value>,
    badge: i64,
    capturing: bool,
    scroll: Option<Value>,
    pending_pw: Option<Value>,
    pw_last_user: Option<(String, String, f64)>,
    pw_chosen: Option<(String, f64)>,
    upgraded: Option<(String, f64)>,
    muted: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Hist {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    ts: f64,
    #[serde(default)]
    n: u64,
    #[serde(default)]
    p: String,
}

type Shared = Arc<Mutex<(f64, Vec<String>)>>; // focus mode: (until, sites), read from WebKit's navigation callback

pub struct App {
    window: Window,
    ui: WebView,
    proxy: EventLoopProxy<Ev>,
    data: PathBuf,
    st: Value,
    tabs: Vec<Tab>,
    next_id: u64,
    history: Vec<Hist>,
    hist_idx: HashMap<String, usize>,
    bookmarks: Vec<Value>,
    bookmarks_version: u64,
    downloads: Vec<Value>,
    downloads_version: u64,
    closed: Vec<Value>,
    shown: Vec<u64>,
    modal_open: bool,
    covered: bool,
    peeking: bool,
    find_open: bool,
    vault: vault::Vault,
    pw_last_use: f64,
    pending_pw: HashMap<u64, Value>,
    pw_seq: u64,
    http_allowed: HashSet<String>,
    lookalike_ok: HashSet<String>,
    focus: Shared,
    render_dirty: bool,
    state_dirty: bool,
    hist_dirty: Option<f64>,
    bm_dirty: Option<f64>,
    dl_dirty: Option<f64>,
    priv_seen: f64,
    _menu: muda::Menu,
    #[cfg(target_os = "macos")]
    rules: std::rc::Rc<std::cell::RefCell<Vec<objc2::rc::Retained<objc2_web_kit::WKContentRuleList>>>>,
    scriptlets: Option<String>, // uBlock Origin Lite bundle, None until loaded
    update: Value, // {status, version, notes, progress, error} as the UI expects, plus the signed file entry
    update_next: f64, // next automatic update check
    shot: Option<(WebView, PathBuf, f64, bool)>,
    // location: prompts waiting for an answer (prompt id -> origin, asks as (tab id, request id, watch)),
    // asks being served (tab, request, watch, timestamp of the last fix sent) and the CoreLocation manager while any is
    geo_asks: std::collections::HashMap<u64, (String, Vec<(u64, u64, bool)>)>,
    ext_asks: HashMap<u64, (String, String)>, // "open another app" prompts: id -> (origin, url)
    geo_wait: Vec<(u64, u64, bool, f64)>,
    geo_mgr: Option<objc2::rc::Retained<objc2_core_location::CLLocationManager>>,
}

fn now() -> f64 {
    vault::now()
}
fn uid(prefix: &str) -> String {
    format!("{prefix}{:x}{:04x}", now() as u64, rand::random::<u16>())
}
fn geo_denied() -> Value {
    json!({ "code": 1, "message": "User denied Geolocation" })
}
fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_matches(['[', ']']).to_string())).unwrap_or_default()
}
fn is_web_scheme(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
    ["http", "https", "about", "data", "blob", "javascript", "file", "ws", "wss", "almacui"].contains(&scheme.as_str())
}
fn site_of(url: &str) -> String {
    let h = host_of(url);
    if h.parse::<std::net::IpAddr>().is_ok() {
        return h; // psl's wildcard rule would make 1.2.186.178 and 9.9.186.178 one "site"
    }
    psl::domain_str(&h).map(String::from).unwrap_or(h)
}
fn is_internal(url: &str) -> bool {
    url.len() >= 8 && url[..8].eq_ignore_ascii_case("almac://")
}
fn is_temp(c: &Option<String>) -> bool {
    c.as_deref().is_some_and(|c| c.starts_with("tmp"))
}
fn is_local_host(h: &str) -> bool {
    h == "localhost" || h.ends_with(".local") || h.parse::<std::net::IpAddr>().is_ok() || !h.contains('.')
}
fn day_key(ts: f64) -> String {
    // civil date from unix ms (UTC, same as toISOString().slice(0,10) in the Electron version)
    let days = (ts / 86_400_000.0).floor() as i64;
    let (z, era);
    z = days + 719_468;
    era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}")
}
// unread count from the title: "(3) Inbox" or "Inbox (12)"
fn title_count(title: &str) -> i64 {
    let num = |s: &str| s.trim_end_matches('+').parse::<i64>().ok();
    if let Some(rest) = title.strip_prefix('(') {
        if let Some((n, _)) = rest.split_once(") ") {
            if let Some(n) = num(n) {
                return n;
            }
        }
    }
    for word in ["Inbox (", "Kotak Masuk ("] {
        if let Some(i) = title.find(word) {
            if let Some((n, _)) = title[i + word.len()..].split_once(')') {
                return num(n).unwrap_or(0);
            }
        }
    }
    0
}
fn strip_tracking(url: &str) -> Option<String> {
    let mut u = url::Url::parse(url).ok()?;
    let pairs: Vec<(String, String)> = u.query_pairs().into_owned().collect();
    let keep: Vec<_> = pairs.iter().filter(|(k, _)| !(k.starts_with("utm_") || TRACKING.contains(&k.as_str()))).collect();
    if keep.len() == pairs.len() {
        return None;
    }
    if keep.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(keep.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
    Some(u.to_string())
}
fn data_store_id(key: &str) -> [u8; 16] {
    use sha2::Digest;
    let h = sha2::Sha256::digest(key.as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&h[..16]);
    id[6] = (id[6] & 0x0f) | 0x40; // valid UUID v4 bits
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}
fn js_str(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

impl App {
    pub fn new(event_loop: &EventLoop<Ev>) -> App {
        let data = store::data_dir();
        let proxy = event_loop.create_proxy();
        let mut st = json!({ "profiles": [], "activeProfile": null, "tabs": [], "theme": "system", "skin": "classic", "sitePerms": {},
            "sidebar": { "mode": "pinned", "width": SIDEBAR }, "bookmarkBar": true, "favicons": {}, "searchEngine": "google", "newTabPage": "almac",
            "sleepAfter": 10, "zoom": {}, "splitRatio": {}, "blockJavaScript": false, "cookiePolicy": "allow", "doNotTrack": false, "httpsOnly": true,
            "stripTracking": true, "adblock": true, "adblockPaused": [], "hideShorts": false, "privateWipeAfter": 0, "stats": {}, "pwLockAfter": 15, "pwDir": "",
            "dl": { "mode": "auto", "dir": "", "lastDir": "" }, "tabGroups": {}, "boosts": {}, "certTrust": {}, "seenVersion": "",
            "focus": { "until": 0, "sites": ["youtube.com", "x.com", "twitter.com", "instagram.com", "facebook.com", "tiktok.com", "reddit.com"] } });
        if let Some(Value::Object(saved)) = store::read_json(&data.join("state.json")) {
            st.as_object_mut().unwrap().extend(saved);
        }

        #[cfg(target_os = "macos")]
        let wb = {
            use tao::platform::macos::WindowBuilderExtMacOS;
            WindowBuilder::new().with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
                .with_traffic_light_inset(LogicalPosition::new(16.0, 13.0))
        };
        #[cfg(not(target_os = "macos"))]
        let wb = WindowBuilder::new();
        let window = wb.with_title("Almac Browruster").with_inner_size(LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(LogicalSize::new(SIDEBAR_MIN + PAGE_MIN + GAP * 2.0, 400.0))
            .build(event_loop).expect("window");

        let p = proxy.clone();
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let ui = WebViewBuilder::new()
            .with_bounds(Rect { position: LogicalPosition::new(0.0, 0.0).into(), size: size.into() })
            .with_custom_protocol("almacui".into(), |_, req| {
                let path = req.uri().path().trim_start_matches('/');
                let path = if path.is_empty() { "ui/index.html" } else { path };
                match Assets::get(path) {
                    Some(f) => wry::http::Response::builder().header("Content-Type", f.metadata.mimetype()).body(f.data),
                    None => wry::http::Response::builder().status(404).body(std::borrow::Cow::Borrowed(&b""[..])),
                }
                .unwrap()
            })
            .with_url("almacui://localhost/ui/index.html")
            .with_initialization_script(UI_SHIM)
            .with_ipc_handler(move |req| { let _ = p.send_event(Ev::Ui(req.into_body())); })
            // the UI window has window.almac: never load an outside site in it (e.g. a link dragged onto the sidebar)
            .with_navigation_handler(|url| url.starts_with("almacui://"))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_devtools(cfg!(debug_assertions))
            .with_accept_first_mouse(true)
            .build_as_child(&window).expect("ui webview");

        let menu = build_menu();
        #[cfg(target_os = "macos")]
        menu.init_for_nsapp();
        let p = proxy.clone();
        muda::MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: muda::MenuEvent| { let _ = p.send_event(Ev::Menu(e.id.0)); })));

        let vault_dir = st["pwDir"].as_str().filter(|d| !d.is_empty() && std::path::Path::new(d).is_dir()).map(PathBuf::from).unwrap_or(data.clone());
        let focus = Arc::new(Mutex::new((0.0, vec![])));
        #[cfg(target_os = "macos")]
        crate::tls::install(proxy.clone(), &ui, &st["certTrust"]);
        let mut app = App {
            window, ui, proxy, st, tabs: vec![], next_id: 1, history: vec![], hist_idx: HashMap::new(), bookmarks: vec![], bookmarks_version: 0,
            downloads: vec![], downloads_version: 0, closed: vec![], shown: vec![], modal_open: false, covered: false, peeking: false, find_open: false,
            vault: vault::Vault::new(vault_dir.join("passwords.vault")), pw_last_use: 0.0, pending_pw: HashMap::new(), pw_seq: 0,
            http_allowed: HashSet::new(), lookalike_ok: HashSet::new(), focus, render_dirty: false, state_dirty: false, hist_dirty: None,
            bm_dirty: None, dl_dirty: None, priv_seen: 0.0, _menu: menu, data,
            #[cfg(target_os = "macos")]
            rules: Default::default(),
            shot: None,
            geo_asks: Default::default(),
            ext_asks: HashMap::new(),
            geo_wait: Vec::new(),
            geo_mgr: None,
            update: json!({ "status": "idle" }),
            update_next: now() + 15_000.0,
            scriptlets: std::fs::read_to_string(store::data_dir().join("adblock-scriptlets.js")).ok(), // cached: tabs restored at launch get them too
        };
        app.load();
        app
    }

    fn load(&mut self) {
        let st = &mut self.st;
        if !SKINS.iter().any(|(s, _)| st["skin"] == *s) {
            st["skin"] = json!("classic");
        }
        if !st["profiles"].is_array() || st["profiles"].as_array().unwrap().is_empty() {
            st["profiles"] = json!([{ "id": "p1", "name": "Personal", "color": "#41a6f6" }]);
        }
        let ap = st["activeProfile"].clone();
        let profiles = st["profiles"].as_array_mut().unwrap();
        profiles.retain(|p| p["ephemeral"] != true);
        for p in profiles.iter_mut() {
            let ws = p["workspaces"].as_array().and_then(|w| w.iter().find(|w| w["id"] == p["activeWs"]).or(w.first())).cloned()
                .unwrap_or_else(|| json!({ "id": uid("w"), "name": "Main" }));
            p["activeWs"] = ws["id"].clone();
            p["workspaces"] = json!([ws]);
        }
        let first = profiles[0]["id"].clone();
        if !profiles.iter().any(|p| p["id"] == ap) {
            st["activeProfile"] = first;
        }
        for t in st["tabs"].take().as_array().cloned().unwrap_or_default() {
            let s = |k: &str| t[k].as_str().map(String::from);
            let Some(profile_id) = s("profileId").filter(|id| self.profile(id).is_some()) else { continue };
            let p = self.profile(&profile_id).unwrap();
            let container = s("container").filter(|c| p["containers"].as_array().is_some_and(|cs| cs.iter().any(|x| x["id"] == *c)));
            let ws_id = p["activeWs"].as_str().unwrap_or("").to_string();
            let id = self.next_id;
            self.next_id += 1;
            self.tabs.push(Tab {
                id, profile_id, ws_id, url: s("url").unwrap_or_default(), title: s("title").unwrap_or_default(), favicon: s("favicon"),
                last_active: t["lastActive"].as_f64().unwrap_or(0.0), group: s("group"), pinned: t["pinned"] == true, pin_url: s("pinUrl"),
                tg: s("tg"), container, awake: t["awake"] == true, opens: t["opens"].as_u64().unwrap_or(0), ..Default::default()
            });
        }
        if let Some(Value::Array(h)) = store::read_json(&self.data.join("history.json")) {
            self.history = h.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect();
        }
        self.reindex();
        if let Some(Value::Array(b)) = store::read_json(&self.data.join("bookmarks.json")) {
            self.bookmarks = b;
        }
        for (i, b) in self.bookmarks.iter_mut().enumerate() {
            if let Some(f) = b["folder"].as_str().map(String::from) {
                b["path"] = json!(if f.is_empty() { vec![] } else { f.split(" / ").map(String::from).collect::<Vec<_>>() });
                b.as_object_mut().unwrap().remove("folder");
            }
            if !b["path"].is_array() {
                b["path"] = json!([]);
            }
            if !b["order"].is_number() {
                b["order"] = json!(i);
            }
        }
        if let Some(Value::Array(d)) = store::read_json(&self.data.join("downloads.json")) {
            self.downloads = d.into_iter().map(|mut d| { if d["state"] == "progressing" || d["state"] == "paused" { d["state"] = json!("interrupted") } d }).collect();
        }
        *self.focus.lock().unwrap() = (self.st["focus"]["until"].as_f64().unwrap_or(0.0), self.focus_sites());
        self.apply_theme();
    }

    pub fn start(&mut self) {
        self.window.set_focus();
        self.layout();
        let id = self.st["activeProfile"].as_str().unwrap_or("").to_string();
        self.switch_profile(&id);
        self.start_adblock();
    }

    fn import_almac_cookies(&mut self) {
        let stores = match crate::cookie_import::read_all() {
            Ok(s) => s,
            Err(e) => return self.toast(&format!("Could not import logins: {e}")),
        };
        let mut n = 0;
        #[cfg(target_os = "macos")]
        {
            use objc2::rc::Retained;
            use objc2::runtime::AnyObject;
            use objc2_foundation::{NSDate, NSDictionary, NSHTTPCookie, NSString, NSUUID};
            let mtm = objc2::MainThreadMarker::new().expect("main thread");
            for (key, cookies) in &stores {
                let id = NSUUID::from_bytes(data_store_id(key));
                let store = unsafe { objc2_web_kit::WKWebsiteDataStore::dataStoreForIdentifier(&id, mtm) };
                let jar = unsafe { store.httpCookieStore() };
                for c in cookies {
                    // NSHTTPCookie property keys are these plain strings ("HttpOnly" has no public constant)
                    let mut props: Vec<(&str, Retained<AnyObject>)> = vec![
                        ("Domain", NSString::from_str(&c.domain).into()), ("Name", NSString::from_str(&c.name).into()),
                        ("Value", NSString::from_str(&c.value).into()), ("Path", NSString::from_str(&c.path).into()),
                    ];
                    if let Some(e) = c.expires { props.push(("Expires", NSDate::dateWithTimeIntervalSince1970(e).into())); }
                    if c.secure { props.push(("Secure", NSString::from_str("TRUE").into())); }
                    if c.http_only { props.push(("HttpOnly", NSString::from_str("TRUE").into())); }
                    if let Some(s) = c.same_site { props.push(("SameSite", NSString::from_str(s).into())); }
                    let keys: Vec<Retained<NSString>> = props.iter().map(|(k, _)| NSString::from_str(k)).collect();
                    let dict = NSDictionary::from_retained_objects(&keys.iter().map(|k| &**k).collect::<Vec<_>>(), &props.into_iter().map(|(_, v)| v).collect::<Vec<_>>());
                    if let Some(cookie) = unsafe { NSHTTPCookie::cookieWithProperties(&dict) } {
                        unsafe { jar.setCookie_completionHandler(&cookie, None) };
                        n += 1;
                    }
                }
            }
        }
        self.toast(&format!("Imported {n} cookies from Almac Browser ({} profiles). Reload your tabs to use the logins.", stores.len()));
    }

    // ---------- helpers ----------
    fn profile(&self, id: &str) -> Option<&Value> {
        self.st["profiles"].as_array()?.iter().find(|p| p["id"] == id)
    }
    fn profile_mut(&mut self, id: &str) -> Option<&mut Value> {
        self.st["profiles"].as_array_mut()?.iter_mut().find(|p| p["id"] == id)
    }
    fn active_profile(&self) -> String {
        self.st["activeProfile"].as_str().unwrap_or("").to_string()
    }
    fn active_ws(&self, pid: &str) -> String {
        self.profile(pid).and_then(|p| p["activeWs"].as_str()).unwrap_or("").to_string()
    }
    fn ephemeral(&self, pid: &str) -> bool {
        self.profile(pid).is_some_and(|p| p["ephemeral"] == true)
    }
    fn idx(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    fn arg_id(arg: &Value) -> u64 {
        arg.as_u64().or_else(|| arg.as_f64().map(|f| f as u64)).unwrap_or(0)
    }
    fn active(&self) -> Option<usize> {
        let (p, ws) = (self.active_profile(), self.active_ws(&self.active_profile()));
        (0..self.tabs.len()).filter(|&i| self.tabs[i].profile_id == p && self.tabs[i].ws_id == ws)
            .max_by(|&a, &b| self.tabs[a].last_active.total_cmp(&self.tabs[b].last_active))
    }
    fn ws_tabs(&self) -> Vec<usize> {
        let (p, ws) = (self.active_profile(), self.active_ws(&self.active_profile()));
        let mut v: Vec<usize> = (0..self.tabs.len()).filter(|&i| self.tabs[i].profile_id == p && self.tabs[i].ws_id == ws).collect();
        v.sort_by_key(|&i| !self.tabs[i].pinned);
        v
    }
    fn engine(&self) -> (&'static str, &'static str, &'static str, &'static str, &'static str) {
        *ENGINES.iter().find(|e| self.st["searchEngine"] == e.0).unwrap_or(&ENGINES[0])
    }
    fn to_url(&self, input: &str) -> String {
        let input = input.trim();
        let has_scheme = input.find("://").is_some_and(|i| i > 0 && input[..i].chars().all(|c| c.is_ascii_alphabetic()));
        if has_scheme || input.starts_with("about:") {
            return input.to_string();
        }
        let looks_like_host = !input.contains(char::is_whitespace) && input.rsplit_once('.').is_some_and(|(a, b)| !a.is_empty() && b.len() >= 2);
        if looks_like_host || input.starts_with("localhost") {
            let host = host_of(&format!("http://{input}"));
            // internal hosts (router, NAS, localhost) rarely have https
            return format!("{}://{input}", if is_local_host(&host) && host.parse::<std::net::IpAddr>().is_ok() || host == "localhost" { "http" } else { "https" });
        }
        format!("{}{}", self.engine().2, url::form_urlencoded::byte_serialize(input.as_bytes()).collect::<String>())
    }
    fn new_tab_url(&self) -> String {
        if self.st["newTabPage"] == "engine" { self.engine().3.into() } else { String::new() }
    }
    fn focus_sites(&self) -> Vec<String> {
        self.st["focus"]["sites"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
    }
    fn focus_on(&self) -> bool {
        self.st["focus"]["until"].as_f64().unwrap_or(0.0) > now()
    }
    pub fn emit(&self, ch: &str, payload: Value) {
        let _ = self.ui.evaluate_script(&format!("window.__almacEmit && __almacEmit({},{})", js_str(&ch), js_str(&payload)));
    }
    fn toast(&self, text: &str) {
        self.emit("toast", json!(text));
    }
    fn mark(&mut self) {
        self.render_dirty = true;
    }
    pub fn render_pending(&self) -> bool {
        self.render_dirty
    }
    pub fn flush_if_dirty(&mut self) {
        if self.render_dirty {
            self.render_dirty = false;
            self.flush();
        }
    }
    pub fn layout_and_render(&mut self) {
        self.layout();
        self.mark();
    }
    fn reindex(&mut self) {
        self.hist_idx = self.history.iter().enumerate().map(|(i, h)| (format!("{}\n{}", h.p, h.url), i)).collect();
    }

    // ---------- layout ----------
    fn content_size(&self) -> (f64, f64) {
        let s = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        (s.width, s.height)
    }
    fn side_width(&self) -> f64 {
        let w = self.st["sidebar"]["width"].as_f64().unwrap_or(SIDEBAR);
        w.min(SIDEBAR_MAX).min(self.content_size().0 - PAGE_MIN - GAP * 2.0).max(SIDEBAR_MIN)
    }
    fn visible_tabs(&self) -> Vec<usize> {
        let Some(a) = self.active() else { return vec![] };
        let Some(g) = &self.tabs[a].group else { return vec![a] };
        match (0..self.tabs.len()).find(|&i| i != a && self.tabs[i].group.as_ref() == Some(g)) {
            Some(b) if b < a => vec![b, a],
            Some(b) => vec![a, b],
            None => vec![a],
        }
    }
    fn layout(&mut self) {
        let (w, h) = self.content_size();
        let _ = self.ui.set_bounds(Rect { position: LogicalPosition::new(0.0, 0.0).into(), size: LogicalSize::new(w, h).into() });
        let hidden = self.modal_open || self.peeking || self.covered;
        let vis: Vec<usize> = if hidden { vec![] } else { self.visible_tabs().into_iter().filter(|&i| self.tabs[i].load_error.is_none() && !self.tabs[i].url.is_empty() && !is_internal(&self.tabs[i].url)).collect() };
        for &i in &vis {
            if self.tabs[i].view.is_none() {
                self.wake(i);
            }
        }
        let side = if self.st["sidebar"]["mode"] == "pinned" { self.side_width() } else { 0.0 };
        let bar = if self.st["bookmarkBar"] == true || self.find_open { BAR_H } else { 0.0 };
        let (x, y) = (side + GAP, GAP + bar);
        let (ww, hh) = ((w - x - GAP).max(0.0), (h - y - GAP).max(0.0));
        let bounds: Vec<(f64, f64, f64, f64)> = if vis.len() < 2 {
            vec![(x, y, ww, hh)]
        } else {
            let ratio = self.tabs[vis[0]].group.as_ref().and_then(|g| self.st["splitRatio"][g].as_f64()).unwrap_or(0.5);
            let lw = ((ww - GAP) * ratio).round();
            vec![(x, y, lw, hh), (x + lw + GAP, y, (ww - lw - GAP).max(0.0), hh)]
        };
        let shown: Vec<u64> = vis.iter().map(|&i| self.tabs[i].id).collect();
        let t = now();
        for tab in self.tabs.iter_mut() {
            let Some(v) = &tab.view else { continue };
            if let Some(k) = shown.iter().position(|&id| id == tab.id) {
                let (bx, by, bw, bh) = bounds[k];
                let _ = v.set_bounds(Rect { position: LogicalPosition::new(bx, by).into(), size: LogicalSize::new(bw, bh).into() });
                let _ = v.set_visible(true);
            } else if self.shown.contains(&tab.id) {
                let _ = v.set_visible(false);
                tab.seen_at = t;
            }
        }
        self.shown = shown;
    }

    // ---------- tabs ----------
    fn wake(&mut self, i: usize) {
        let t = &self.tabs[i];
        if t.view.is_some() || t.url.is_empty() || is_internal(&t.url) {
            return;
        }
        let (id, url) = (t.id, t.url.clone());
        let ephemeral = self.ephemeral(&t.profile_id) || is_temp(&t.container);
        let store_key = match &t.container { Some(c) => format!("{}~{c}", t.profile_id), None => t.profile_id.clone() };
        let px = move |p: &EventLoopProxy<Ev>, e: PageEv| { let _ = p.send_event(Ev::Page(id, e)); };
        let (p1, p2, p3, p4, p5, p6, p7) = (self.proxy.clone(), self.proxy.clone(), self.proxy.clone(), self.proxy.clone(), self.proxy.clone(), self.proxy.clone(), self.proxy.clone());
        let (p8, p9) = (self.proxy.clone(), self.proxy.clone());
        let focus = self.focus.clone();
        let dl_dir = self.download_dir();
        let mut b = WebViewBuilder::new()
            .with_url(&url)
            .with_visible(false)
            .with_bounds(Rect { position: LogicalPosition::new(0.0, 0.0).into(), size: LogicalSize::new(10.0, 10.0).into() })
            .with_initialization_script_for_main_only(PAGE_JS, true)
            .with_initialization_script_for_main_only(YOUTUBE_JS, true) // must run before YouTube's own scripts (fetch hook)
            .with_ipc_handler(move |req| { let uri = req.uri().to_string(); px(&p1, PageEv::Ipc(uri, req.into_body())) })
            .with_document_title_changed_handler(move |title| px(&p2, PageEv::Title(title)))
            .with_on_page_load_handler(move |e, url| px(&p3, PageEv::Load(matches!(e, PageLoadEvent::Started), url)))
            // window.open with a size (OAuth, consoles) = popup window; target=_blank link = new tab
            .with_new_window_req_handler(move |url, f| if !is_web_scheme(&url) { px(&p9, PageEv::External(url)); NewWindowResponse::Deny }
                else if f.size.is_some() { NewWindowResponse::Allow } else { px(&p4, PageEv::NewTab(url)); NewWindowResponse::Deny })
            .with_download_started_handler(move |url, path| {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !n.is_empty())
                    .or_else(|| url::Url::parse(&url).ok().and_then(|u| u.path_segments()?.next_back().map(String::from)).filter(|n| !n.is_empty()))
                    .unwrap_or_else(|| "download".into());
                *path = unique_path(&dl_dir, &name);
                px(&p5, PageEv::DownloadStart(url, path.clone()));
                true
            })
            .with_download_completed_handler(move |url, _, ok| px(&p6, PageEv::DownloadDone(url, ok)))
            // focus mode: distracting sites are blocked in every frame
            .with_navigation_handler(move |url| {
                // WebKit cannot open app links ("Open in Teams/Zoom"): hand them to macOS after asking
                if !is_web_scheme(&url) {
                    px(&p8, PageEv::External(url));
                    return false;
                }
                let (until, sites) = &*focus.lock().unwrap();
                let h = host_of(&url);
                !(*until > now() && sites.iter().any(|s| h == *s || h.ends_with(&format!(".{s}"))))
            })
            // Google serves its old sign-in page to WKWebView's default UA (no "Safari/" token)
            // shortcut: Safari version is fixed, bump it when Safari updates
            .with_user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.0 Safari/605.1.15")
            .with_devtools(true)
            .with_back_forward_navigation_gestures(true)
            .with_autoplay(true)
            .with_hotkeys_zoom(true);
        if !ephemeral {
            b = b.with_initialization_script_for_main_only(pw_script(), true);
        }
        if self.st["blockJavaScript"] == true {
            b = b.with_javascript_disabled();
        }
        if let (true, Some(js)) = (self.st["adblock"] == true, &self.scriptlets) {
            b = b.with_initialization_script_for_main_only(&crate::adblock::scriptlet_script(js, &self.paused_sites()), true);
        }
        #[cfg(target_os = "macos")]
        {
            b = b.with_on_web_content_process_terminate_handler(move || px(&p7, PageEv::Crashed));
            if !ephemeral {
                b = b.with_data_store_identifier(data_store_id(&store_key));
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (p7, store_key);
        if ephemeral {
            b = b.with_incognito(true);
        }
        match b.build_as_child(&self.window) {
            Ok(v) => {
                #[cfg(target_os = "macos")]
                {
                    round_corners(&v);
                    crate::dl::install(); // wry registers its download delegate class with the first tab
                }
                let t = &mut self.tabs[i];
                t.view = Some(v);
                t.load_start = now();
                self.sync_rules(i);
            }
            Err(e) => eprintln!("could not create page: {e}"),
        }
    }

    fn sleep(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        if let Some(v) = t.view.take() {
            let _ = v.set_visible(false);
            drop(v); // WebKit closes the page process
        }
        t.load_start = 0.0;
        t.capturing = false;
        self.shown.retain(|&id| id != self.tabs[i].id);
    }

    fn select(&mut self, i: usize) {
        if self.find_open && Some(i) != self.active() {
            self.find_close();
        }
        let t = &mut self.tabs[i];
        t.opens += 1;
        t.last_active = now();
        let (pid, ws) = (t.profile_id.clone(), t.ws_id.clone());
        self.st["activeProfile"] = json!(pid);
        if let Some(p) = self.profile_mut(&pid) {
            p["activeWs"] = json!(ws);
        }
        self.wake(i);
        self.layout();
        if let Some(v) = &self.tabs[i].view {
            let _ = v.focus();
        }
        self.mark();
    }

    fn new_tab(&mut self, url: Option<String>, pid: Option<String>, focus: bool, container: Option<String>) -> u64 {
        let pid = pid.unwrap_or_else(|| self.active_profile());
        let id = self.next_id;
        self.next_id += 1;
        let t = Tab { id, ws_id: self.active_ws(&pid), profile_id: pid, url: url.unwrap_or_else(|| self.new_tab_url()), last_active: now(), container, ..Default::default() };
        self.tabs.insert(0, t);
        self.wake(0);
        if focus {
            self.select(0);
        } else {
            self.mark();
        }
        id
    }

    fn unsplit(&mut self, i: usize) {
        if let Some(g) = self.tabs[i].group.clone() {
            for t in self.tabs.iter_mut().filter(|t| t.group.as_ref() == Some(&g)) {
                t.group = None;
            }
            if let Some(m) = self.st["splitRatio"].as_object_mut() {
                m.remove(&g);
            }
        }
    }

    fn close_tab(&mut self, i: usize) {
        let t = &self.tabs[i];
        if !t.url.is_empty() && !self.ephemeral(&t.profile_id) && !is_temp(&t.container) {
            self.closed.push(json!({ "url": t.url, "profileId": t.profile_id, "wsId": t.ws_id, "container": t.container }));
            if self.closed.len() > 20 {
                self.closed.remove(0);
            }
        }
        self.unsplit(i);
        self.sleep(i);
        self.tabs.remove(i);
        match self.active() {
            Some(n) => self.select(n),
            None => self.layout_and_render(),
        }
    }

    fn pin_locked(&self, i: usize, url: &str) -> bool {
        let t = &self.tabs[i];
        let auth = ["accounts.google.com", "login.microsoftonline.com", "login.live.com", "appleid.apple.com", "okta.com", "auth0.com", "onelogin.com"];
        let h = host_of(url);
        t.pinned && t.pin_url.as_ref().is_some_and(|p| url.starts_with("http") && site_of(url) != site_of(p))
            && !auth.iter().any(|a| h == *a || h.ends_with(&format!(".{a}")))
            && !["login.", "auth.", "sso.", "id."].iter().any(|p| h.starts_with(p))
    }

    fn go_to(&mut self, url: String) {
        let Some(i) = self.active() else { self.new_tab(Some(url), None, true, None); return };
        if self.pin_locked(i, &url) {
            let pin = self.tabs[i].pin_url.clone().unwrap_or_default();
            self.toast(&format!("Pinned tab stays on {}, opened in a new tab. Right-click it › Edit pinned tab to change", site_of(&pin)));
            let (pid, c) = (self.tabs[i].profile_id.clone(), self.tabs[i].container.clone());
            self.new_tab(Some(url), Some(pid), true, c);
            return;
        }
        let t = &mut self.tabs[i];
        t.load_error = None;
        if let Some(v) = &t.view {
            let _ = v.load_url(&url);
            t.url = url;
        } else {
            t.url = url;
            self.wake(i);
        }
        self.layout_and_render();
    }

    fn open_page(&mut self, page: &str, here: bool) {
        let (name, sub) = page.split_once('/').unwrap_or((page, ""));
        let Some(&(_, title)) = TAB_PAGES.iter().find(|(n, _)| *n == name) else { return };
        let url = format!("almac://{name}/{sub}");
        let found = if here { self.active() } else { self.ws_tabs().into_iter().find(|&i| self.tabs[i].url.starts_with(&format!("almac://{name}/"))) };
        let i = match found {
            Some(i) => i,
            None => {
                let id = self.new_tab(Some(url.clone()), None, false, None);
                self.idx(id).unwrap()
            }
        };
        self.sleep(i);
        let t = &mut self.tabs[i];
        t.url = url;
        t.title = title.into();
        t.favicon = None;
        t.load_error = None;
        self.select(i);
    }

    pub fn open_from_outside(&mut self, url: &str) {
        if url.starts_with("http:") || url.starts_with("https:") || url.starts_with("file:") {
            self.new_tab(Some(url.to_string()), None, true, None);
            self.window.set_focus();
        }
    }

    fn switch_profile(&mut self, id: &str) {
        if self.profile(id).is_none() {
            return;
        }
        self.st["activeProfile"] = json!(id);
        match self.active() {
            Some(i) => self.select(i),
            None => { self.new_tab(None, None, true, None); }
        }
    }

    fn add_history(&mut self, i: usize, visit: bool) {
        let t = &self.tabs[i];
        let temp = self.profile(&t.profile_id).is_some_and(|p| p["tempAfter"].as_f64().unwrap_or(0.0) > 0.0);
        if !t.url.starts_with("http") || self.ephemeral(&t.profile_id) || temp || is_temp(&t.container) {
            return;
        }
        let key = format!("{}\n{}", t.profile_id, t.url);
        let k = match self.hist_idx.get(&key) {
            Some(&k) => k,
            None => {
                self.history.push(Hist { url: t.url.clone(), title: String::new(), ts: 0.0, n: 0, p: t.profile_id.clone() });
                self.hist_idx.insert(key, self.history.len() - 1);
                self.history.len() - 1
            }
        };
        let h = &mut self.history[k];
        if !t.title.is_empty() {
            h.title = t.title.clone();
        }
        h.ts = now();
        if visit {
            h.n += 1;
        }
        if self.history.len() > HISTORY_MAX {
            self.history.sort_by(|a, b| b.ts.total_cmp(&a.ts));
            self.history.truncate(HISTORY_MAX);
            self.reindex();
        }
        self.hist_dirty.get_or_insert(now());
    }

    fn find_close(&mut self) {
        if let Some(i) = self.active() {
            if let Some(v) = &self.tabs[i].view {
                let _ = v.evaluate_script("window.__almacFind && __almacFind('')");
            }
        }
        self.find_open = false;
        self.layout();
        self.mark();
    }

    fn download_dir(&self) -> PathBuf {
        self.st["dl"]["dir"].as_str().filter(|d| !d.is_empty() && std::path::Path::new(d).is_dir()).map(PathBuf::from)
            .or_else(dirs::download_dir).unwrap_or_else(std::env::temp_dir)
    }

    fn apply_theme(&mut self) {
        let skin_mode = SKINS.iter().find(|(s, _)| self.st["skin"] == *s).map(|s| s.1).unwrap_or("");
        let mode = if skin_mode.is_empty() { self.st["theme"].as_str().unwrap_or("system") } else { skin_mode };
        self.window.set_theme(match mode { "dark" => Some(Theme::Dark), "light" => Some(Theme::Light), _ => None });
    }

    // ---------- state to UI ----------
    fn flush(&mut self) {
        let a = self.active();
        let pid = self.active_profile();
        let ws = self.active_ws(&pid);
        let prof = self.profile(&pid).cloned().unwrap_or(Value::Null);
        let mut ws_tabs = self.ws_tabs();
        ws_tabs.sort_by_key(|&i| !self.tabs[i].pinned);
        let tabs: Vec<Value> = ws_tabs.iter().map(|&i| {
            let t = &self.tabs[i];
            let container = if is_temp(&t.container) { json!({ "id": t.container, "name": "Disposable", "color": "#ff6b7a", "temp": true }) }
                else { t.container.as_ref().and_then(|c| prof["containers"].as_array()?.iter().find(|x| x["id"] == *c).cloned()).unwrap_or(Value::Null) };
            json!({ "id": t.id, "title": if t.title.is_empty() { if t.url.is_empty() { "New tab" } else { &t.url } } else { &t.title }, "url": t.url,
                "split": t.group.is_some(), "favicon": t.favicon, "sleeping": t.view.is_none() && !t.url.is_empty() && !is_internal(&t.url),
                "active": Some(i) == a, "pinned": t.pinned, "awake": t.awake, "atPin": !t.pinned || t.pin_url.as_deref() == Some(&t.url),
                "pinUrl": t.pin_url.clone().unwrap_or_default(), "loading": t.load_start > 0.0, "count": if t.badge != 0 { t.badge } else { title_count(&t.title) },
                "capturing": t.capturing, "audible": false, "muted": t.muted, "tg": t.tg, "code": "", "codeTitle": "", "container": container })
        }).collect();
        let at = a.map(|i| &self.tabs[i]);
        let url = at.map(|t| t.load_error.as_ref().and_then(|e| e["url"].as_str()).map(String::from).unwrap_or(t.url.clone())).unwrap_or_default();
        #[cfg(target_os = "macos")]
        let forced = crate::tls::overridden(&host_of(&url));
        #[cfg(not(target_os = "macos"))]
        let forced = false;
        let security = if url.starts_with("https:") && !forced { "secure" } else if url.starts_with("http:") { "insecure" } else { "neutral" };
        let vis = self.visible_tabs();
        let split = if vis.len() == 2 {
            let g = self.tabs[vis[0]].group.clone().unwrap_or_default();
            json!({ "ratio": self.st["splitRatio"][&g].as_f64().unwrap_or(0.5), "activeSide": vis.iter().position(|&x| Some(x) == a) })
        } else { Value::Null };
        let host = at.map(|t| host_of(&t.url)).unwrap_or_default();
        let live: Vec<&Value> = self.downloads.iter().filter(|d| d["state"] == "progressing").collect();
        // all running downloads together: 0..1, -1 = a size is unknown (ring spins)
        let dl_total: f64 = live.iter().map(|d| d["total"].as_f64().unwrap_or(0.0)).sum();
        let dl_progress = if live.is_empty() { 0.0 } else if live.iter().any(|d| d["total"].as_f64().unwrap_or(0.0) <= 0.0) { -1.0 }
            else { live.iter().map(|d| d["received"].as_f64().unwrap_or(0.0)).sum::<f64>() / dl_total };
        let today = day_key(now());
        let engine = self.engine();
        let state = json!({
            "profiles": self.st["profiles"], "activeProfile": pid,
            "workspaces": prof["workspaces"].as_array().map(|w| w.iter().map(|w| { let mut w = w.clone(); w["tabs"] = json!(ws_tabs.len()); w }).collect::<Vec<_>>()),
            "activeWs": ws, "accent": prof["color"], "tabs": tabs, "tabGroups": self.st["tabGroups"], "url": url,
            "loadError": at.and_then(|t| t.load_error.clone()),
            "loading": at.filter(|t| t.load_start > 0.0).map(|t| json!({ "progress": 0.5, "since": t.load_start, "host": host })),
            "security": security,
            "bookmarked": at.is_some_and(|t| self.bookmarks.iter().any(|b| b["p"] == t.profile_id && b["folder"] != true && b["url"] == t.url)),
            "blocked": 0, "adblock": self.st["adblock"], "theme": self.st["theme"], "skin": self.st["skin"],
            "sidebar": { "mode": self.st["sidebar"]["mode"], "width": self.side_width() }, "bookmarkBar": self.st["bookmarkBar"], "split": split,
            "zoom": (self.st["zoom"][&host].as_f64().unwrap_or(1.0) * 100.0).round(),
            "downloadsVersion": self.downloads_version, "downloadsActive": live.len(), "dlProgress": dl_progress,
            "searchEngine": self.st["searchEngine"], "engineName": engine.1, "newTabPage": self.st["newTabPage"], "sleepAfter": self.st["sleepAfter"],
            "engines": ENGINES.iter().map(|e| json!({ "id": e.0, "name": e.1 })).collect::<Vec<_>>(),
            "bookmarksVersion": format!("{}|{pid}", self.bookmarks_version), "extensions": [],
            "customDns": "", "dnsMode": "auto", "dnsPausedForVpn": false, "blockJavaScript": self.st["blockJavaScript"], "cookiePolicy": self.st["cookiePolicy"],
            "doNotTrack": self.st["doNotTrack"], "hardwareAcceleration": true, "music": false, "httpsOnly": self.st["httpsOnly"],
            "stripTracking": self.st["stripTracking"], "hideShorts": self.st["hideShorts"], "adblockPaused": self.paused_sites(), "privateWipeAfter": self.st["privateWipeAfter"],
            "focusUntil": if self.focus_on() { self.st["focus"]["until"].clone() } else { json!(0) }, "focusSites": self.st["focus"]["sites"],
            "canReopen": !self.closed.is_empty(), "allSleeping": !self.tabs.iter().any(|t| t.view.is_some()), "blockedToday": self.st["stats"][&today].as_u64().unwrap_or(0),
            "dl": { "mode": self.st["dl"]["mode"], "dir": self.download_dir(), "custom": self.st["dl"]["dir"].as_str().is_some_and(|d| !d.is_empty()) },
            "appVersion": env!("CARGO_PKG_VERSION"), "defaultBrowser": false, "canSetDefault": false, "pet": { "out": false }, "tabsEaten": 0,
            "update": self.update,
            "pw": { "setup": self.vault.exists(), "unlocked": self.vault.unlocked(), "hasDrive": false, "dir": self.st["pwDir"], "touchId": false, "canTouchId": false, "lockAfter": self.st["pwLockAfter"] },
        });
        self.emit("state", state);
        self.state_dirty = true;
    }

    fn save_state(&mut self) {
        let priv_ids: HashSet<String> = self.st["profiles"].as_array().into_iter().flatten().filter(|p| p["ephemeral"] == true).filter_map(|p| p["id"].as_str().map(String::from)).collect();
        let tabs: Vec<Value> = self.tabs.iter().filter(|t| !priv_ids.contains(&t.profile_id) && !is_temp(&t.container)
            && !self.profile(&t.profile_id).is_some_and(|p| p["tempAfter"].as_f64().unwrap_or(0.0) > 0.0))
            .map(|t| json!({ "profileId": t.profile_id, "wsId": t.ws_id, "url": t.url, "title": t.title, "favicon": t.favicon, "lastActive": t.last_active,
                "group": t.group, "pinned": t.pinned, "pinUrl": t.pin_url, "tg": t.tg, "container": t.container, "awake": t.awake, "opens": t.opens })).collect();
        if let Some(g) = self.st["tabGroups"].as_object_mut() {
            g.retain(|gid, _| self.tabs.iter().any(|t| t.tg.as_deref() == Some(gid)));
        }
        let mut out = self.st.clone();
        out["tabs"] = json!(tabs);
        if let Some(ps) = out["profiles"].as_array_mut() {
            ps.retain(|p| p["ephemeral"] != true);
        }
        if priv_ids.contains(&self.active_profile()) {
            out["activeProfile"] = out["profiles"][0]["id"].clone();
        }
        let _ = store::write_atomic(&self.data.join("state.json"), out.to_string().as_bytes());
    }

    pub fn save_all(&mut self) {
        self.save_state();
        let _ = store::write_atomic(&self.data.join("history.json"), js_str(&self.history).as_bytes());
        let _ = store::write_atomic(&self.data.join("bookmarks.json"), js_str(&self.bookmarks).as_bytes());
        let priv_ids: Vec<String> = self.st["profiles"].as_array().into_iter().flatten().filter(|p| p["ephemeral"] == true).filter_map(|p| p["id"].as_str().map(String::from)).collect();
        let dls: Vec<&Value> = self.downloads.iter().filter(|d| !priv_ids.iter().any(|p| d["p"] == *p)).collect();
        let _ = store::write_atomic(&self.data.join("downloads.json"), js_str(&dls).as_bytes());
    }

    // ---------- periodic work (1 s) ----------
    pub fn tick(&mut self) {
        let t = now();
        if t > self.update_next {
            self.update_next = t + 6.0 * 3_600_000.0;
            self.update_check(false); // quiet: only says something when there is a new version
        }
        self.geo_poll();
        if let Some(s) = self.shot.as_mut().filter(|s| t > s.2) {
            if s.3 {
                self.shot = None;
            } else {
                #[cfg(target_os = "macos")]
                slide(&s.0, 400.0, 0.3);
                (s.2, s.3) = (t + 500.0, true);
            }
        }
        if std::mem::take(&mut self.state_dirty) {
            self.save_state();
        }
        if self.hist_dirty.is_some_and(|d| t - d > 10_000.0) {
            self.hist_dirty = None;
            let _ = store::write_atomic(&self.data.join("history.json"), js_str(&self.history).as_bytes());
        }
        if self.bm_dirty.is_some_and(|d| t - d > 1000.0) {
            self.bm_dirty = None;
            let _ = store::write_atomic(&self.data.join("bookmarks.json"), js_str(&self.bookmarks).as_bytes());
        }
        // running downloads: bytes so far from WebKit's NSProgress (wry reports none)
        #[cfg(target_os = "macos")]
        {
            let mut changed = false;
            for d in self.downloads.iter_mut().filter(|d| d["state"] == "progressing") {
                if let Some((got, total)) = d["url"].as_str().and_then(crate::dl::progress) {
                    // NSProgress byte count lags far behind; the file on disk is the real count
                    let on_disk = d["path"].as_str().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len() as i64);
                    let got = got.max(on_disk);
                    if d["received"] != got {
                        d["received"] = json!(got.max(0));
                        d["total"] = json!(total.max(0));
                        changed = true;
                    }
                }
            }
            if changed {
                self.dl_dirty.get_or_insert(now());
                self.mark();
            }
        }
        if self.dl_dirty.is_some_and(|d| t - d > 300.0) {
            self.dl_dirty = None;
            self.downloads_version += 1;
            let n = self.downloads.len();
            if n > 200 {
                self.downloads.drain(..n - 200);
            }
            self.save_all();
            self.mark();
        }
        // focus session over
        let until = self.st["focus"]["until"].as_f64().unwrap_or(0.0);
        if until > 0.0 && until <= t {
            self.st["focus"]["until"] = json!(0);
            *self.focus.lock().unwrap() = (0.0, self.focus_sites());
            self.toast("Focus session finished. Nice work!");
            self.mark();
        }
        // vault auto-lock after inactivity
        let lock_after = self.st["pwLockAfter"].as_f64().unwrap_or(15.0) * 60_000.0;
        if self.vault.unlocked() && t - self.pw_last_use > lock_after {
            self.vault.lock();
            self.mark();
        }
        // HTTPS-Only: the upgraded https page never answered -> offer the http version
        for i in 0..self.tabs.len() {
            if let Some((url, since)) = self.tabs[i].upgraded.clone() {
                if t - since > 10_000.0 {
                    self.tabs[i].upgraded = None;
                    self.tabs[i].load_error = Some(json!({ "kind": "https", "code": "no response over HTTPS", "url": url.replacen("https:", "http:", 1), "host": host_of(&url) }));
                    self.sleep(i);
                    self.layout_and_render();
                }
            }
        }
        // memory saver: hidden tabs sleep after sleepAfter minutes (apps & pinned tabs later, meetings never)
        let base = self.st["sleepAfter"].as_f64().unwrap_or(10.0) * 60_000.0;
        if base > 0.0 {
            let apps = ["mail.google.com", "calendar.google.com", "docs.google.com", "web.whatsapp.com", "app.slack.com", "discord.com", "web.telegram.org", "teams.microsoft.com", "outlook.office.com", "notion.so", "figma.com", "linear.app"];
            for i in 0..self.tabs.len() {
                let tb = &self.tabs[i];
                if tb.view.is_none() || self.shown.contains(&tb.id) || tb.awake || tb.capturing {
                    continue;
                }
                let h = host_of(&tb.url);
                let x = if apps.iter().any(|a| h == *a || h.ends_with(&format!(".{a}"))) { 6.0 } else if tb.pinned || tb.badge != 0 || title_count(&tb.title) > 0 { 3.0 } else { 1.0 };
                if t - tb.last_active.max(tb.seen_at) > base * x {
                    self.sleep(i);
                    self.mark();
                }
            }
        }
        // temporary profiles close unused tabs; private mode wipes itself after idle time
        let temp: Vec<(String, f64)> = self.st["profiles"].as_array().into_iter().flatten()
            .filter_map(|p| Some((p["id"].as_str()?.to_string(), p["tempAfter"].as_f64().filter(|m| *m > 0.0)?))).collect();
        for (pid, mins) in temp {
            let stale: Vec<u64> = self.tabs.iter().filter(|x| x.profile_id == pid && !self.shown.contains(&x.id) && !x.pinned && !x.awake && t - x.last_active.max(x.seen_at) > mins * 60_000.0).map(|x| x.id).collect();
            for id in stale {
                if let Some(i) = self.idx(id) {
                    self.close_tab(i);
                }
            }
        }
        let wipe = self.st["privateWipeAfter"].as_f64().unwrap_or(0.0);
        if self.profile(&self.active_profile()).is_some_and(|p| p["ephemeral"] == true) {
            self.priv_seen = t;
        } else if wipe > 0.0 && self.st["profiles"].as_array().is_some_and(|ps| ps.iter().any(|p| p["ephemeral"] == true)) && t - self.priv_seen > wipe * 60_000.0 {
            self.close_private();
        }
    }

    pub fn on_focus(&mut self) {
        if let Some(i) = self.active() {
            if let Some(v) = &self.tabs[i].view {
                let _ = v.focus();
            }
        }
    }

    // ---------- events ----------
    pub fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Ui(body) => {
                let Ok(m) = serde_json::from_str::<Value>(&body) else { return };
                let (ty, arg) = (m["type"].as_str().unwrap_or("").to_string(), m["arg"].clone());
                match m["k"].as_str() {
                    Some("drag") => { let _ = self.window.drag_window(); }
                    Some("zoom") => self.window.set_maximized(!self.window.is_maximized()),
                    Some("cmd") => self.cmd(&ty, arg),
                    Some("ask") => {
                        let id = m["id"].as_u64().unwrap_or(0);
                        if let Some(r) = self.ask(id, &ty, arg) {
                            self.reply(id, r);
                        }
                    }
                    _ => {}
                }
            }
            Ev::Reply(id, r) => self.reply(id, r),
            Ev::Page(id, e) => self.page_event(id, e),
            Ev::Menu(id) => self.menu(&id),
            Ev::Rules(json) => self.compile_rules(json),
            Ev::RulesReady => self.apply_rules(),
            Ev::Shot(png, url, title) => match png {
                Some(png) => { use base64::Engine; self.emit("screenshot", json!({ "png": base64::engine::general_purpose::STANDARD.encode(png), "url": url, "title": title })) }
                None => self.emit("toast", json!("Could not capture this page")),
            },
            Ev::Update(patch) => {
                if let Some(o) = patch.as_object() {
                    for (k, v) in o { self.update[k] = v.clone(); }
                }
                self.mark();
                if self.update["status"] == "ready" {
                    let (app, dir) = (PathBuf::from(self.update["app"].as_str().unwrap_or("")), PathBuf::from(self.update["dir"].as_str().unwrap_or("")));
                    match crate::updater::install(&app, &dir) {
                        Ok(()) => { self.save_all(); std::process::exit(0) } // the script swaps the app once we are gone
                        Err(e) => { self.update = json!({ "status": "error", "error": e }); self.mark(); }
                    }
                }
            }
            Ev::ShotOpen => if let Some((_, path, _, _)) = self.shot.take() { let _ = std::process::Command::new("open").arg(path).spawn(); },
            Ev::Scriptlets(js) => self.scriptlets = Some(js), // tabs opened from now on get them
            Ev::Toast(t) => self.toast(&t),
            Ev::LoadFailed(view, url, code, text, fp) => self.load_failed(view, url, code, text, fp),
        }
    }

    fn reply(&self, id: u64, r: Result<Value, String>) {
        let (ok, v) = match r { Ok(v) => (true, v), Err(e) => (false, json!(e)) };
        let _ = self.ui.evaluate_script(&format!("__almacReply({id},{ok},{})", js_str(&v)));
    }

    fn page_event(&mut self, id: u64, e: PageEv) {
        let Some(i) = self.idx(id) else { return };
        match e {
            PageEv::Title(title) => {
                self.tabs[i].title = title;
                self.add_history(i, false);
                self.mark();
            }
            PageEv::Load(true, url) => self.load_started(i, url),
            PageEv::Load(false, url) => {
                let t = &mut self.tabs[i];
                t.load_start = 0.0;
                t.upgraded = None;
                if !url.is_empty() {
                    t.url = url;
                }
                if let Some(s) = t.scroll.take() {
                    if let Some(v) = &t.view {
                        let _ = v.evaluate_script(&format!("scrollTo({},{})", s[0], s[1]));
                    }
                }
                let host = host_of(&self.tabs[i].url);
                if let (Some(z), Some(v)) = (self.st["zoom"][&host].as_f64(), &self.tabs[i].view) {
                    let _ = v.zoom(z);
                }
                // login form gone after submit = sign-in worked -> offer to save
                if self.tabs[i].pending_pw.is_some() {
                    self.pw_offer(i);
                }
                self.mark();
            }
            PageEv::Ipc(uri, body) => self.page_ipc(i, &uri, &body),
            PageEv::NewTab(url) => {
                let (pid, c) = (self.tabs[i].profile_id.clone(), self.tabs[i].container.clone());
                self.new_tab(Some(url), Some(pid), true, c);
            }
            PageEv::DownloadStart(url, path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.downloads.push(json!({ "id": uid("d"), "url": url, "filename": name, "path": path, "state": "progressing", "received": 0, "total": 0, "ts": now(), "p": self.tabs[i].profile_id }));
                self.emit("download-started", json!(name));
                self.dl_dirty.get_or_insert(now());
            }
            PageEv::DownloadDone(url, ok) => {
                #[cfg(target_os = "macos")]
                crate::dl::finish(&url);
                if let Some(d) = self.downloads.iter_mut().rev().find(|d| d["url"] == url && d["state"] == "progressing") {
                    d["state"] = json!(if ok { "completed" } else { "interrupted" });
                    if ok {
                        let size = d["path"].as_str().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
                        d["received"] = json!(size);
                        d["total"] = json!(size);
                    }
                    let done = json!({ "id": d["id"], "filename": d["filename"], "ok": ok });
                    self.emit("download-done", done); // popup like Chrome's download bubble
                }
                self.dl_dirty.get_or_insert(now());
                self.mark();
            }
            PageEv::External(url) => self.open_external(i, url),
            PageEv::Crashed => {
                let t = &self.tabs[i];
                let r = json!({ "id": t.id, "title": if t.title.is_empty() { &t.url } else { &t.title }, "reason": "crashed" });
                self.sleep(i);
                self.emit("tab-crashed", r);
                self.layout_and_render();
            }
        }
    }

    // main-frame navigation started: the checks Chromium did in webRequest happen here
    // "Open in app" links: per-site permission (openExternal, the same key the Electron version saved), then macOS `open`
    fn open_external(&mut self, i: usize, url: String) {
        let scheme = url.split(':').next().unwrap_or("");
        // a scheme is letters, digits, + - . (so `open` never sees an option); no control characters
        if scheme.is_empty() || !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            || url.chars().any(char::is_control) || url.len() > 8192 {
            return;
        }
        let t = &self.tabs[i];
        let origin = url::Url::parse(&t.url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
        let saved = self.st["sitePerms"][&origin]["openExternal"].as_str().or(self.st["sitePerms"][&t.profile_id][&origin]["openExternal"].as_str());
        match saved {
            Some("allow") => launch(&url),
            Some("block") => {}
            _ => {
                if let Some(a) = self.ext_asks.values_mut().find(|a| a.0 == origin) {
                    a.1 = url; // one prompt per site: the latest link wins
                    return;
                }
                let id = self.geo_asks.keys().chain(self.ext_asks.keys()).max().map_or(1, |k| k + 1);
                self.ext_asks.insert(id, (origin, url));
                self.emit("perm-request", json!({ "id": id, "host": host_of(&self.tabs[i].url), "kinds": ["openExternal"] }));
            }
        }
    }

    // main-frame load failed (wry reports nothing): show the error page instead of loading forever
    fn load_failed(&mut self, view: usize, url: String, code: i64, text: String, fp: Option<String>) {
        #[cfg(target_os = "macos")]
        let Some(i) = self.tabs.iter().position(|t| t.view.as_ref().is_some_and(|v| objc2::rc::Retained::as_ptr(&v.webview()) as usize == view)) else { return };
        #[cfg(not(target_os = "macos"))]
        let Some(i) = Some(view).filter(|_| false) else { return };
        let host = host_of(&url);
        let err = match (self.tabs[i].upgraded.take(), fp) {
            // HTTPS-Only upgrade failed: offer the http version now instead of after the 10 s timer
            (Some((up, _)), _) => json!({ "kind": "https", "code": text, "url": up.replacen("https:", "http:", 1), "host": host_of(&up) }),
            // -1206..=-1200: certificate problems (expired, self-signed, wrong host...)
            (None, Some(fp)) if (-1206..=-1200).contains(&code) => {
                let known = self.st["certTrust"][&host].as_str();
                json!({ "kind": "cert", "code": format!("NSURLError {code}"), "text": text, "url": url, "host": host, "fp": fp,
                    "internal": is_local_host(&host) || host.ends_with(".lan") || host.ends_with(".home.arpa"), "changed": known.is_some_and(|k| k != fp) })
            }
            _ => json!({ "kind": "net", "code": text, "url": url, "host": host }),
        };
        if err["url"].as_str().unwrap_or("").is_empty() {
            return;
        }
        self.tabs[i].load_error = Some(err);
        self.sleep(i);
        self.layout_and_render();
    }

    fn load_started(&mut self, i: usize, url: String) {
        self.tabs[i].load_start = now();
        self.tabs[i].load_error = None;
        let host = host_of(&url);
        let load = |app: &mut App, u: &str| { if let Some(v) = &app.tabs[i].view { let _ = v.load_url(u); } };
        if self.st["stripTracking"] == true {
            if let Some(clean) = strip_tracking(&url) {
                return load(self, &clean);
            }
        }
        if self.pin_locked(i, &url) {
            let pin = self.tabs[i].pin_url.clone().unwrap_or_default();
            load(self, &pin);
            let (pid, c) = (self.tabs[i].profile_id.clone(), self.tabs[i].container.clone());
            self.new_tab(Some(url), Some(pid), true, c);
            return;
        }
        if url.starts_with("http:") && self.st["httpsOnly"] == true && !is_local_host(&host) && !self.http_allowed.contains(&host) {
            let https = url.replacen("http:", "https:", 1);
            self.tabs[i].upgraded = Some((https.clone(), now()));
            return load(self, &https);
        }
        if url.starts_with("http") && !self.lookalike_ok.contains(&host) {
            if let Some((shown, target)) = lookalike::lookalike(&host) {
                self.tabs[i].load_error = Some(json!({ "kind": "lookalike", "code": "LOOKALIKE_DOMAIN", "url": url, "host": host, "shown": shown, "target": target }));
                self.sleep(i);
                self.layout_and_render();
                return;
            }
        }
        if self.st["hideShorts"] == true && (host == "youtube.com" || host.ends_with(".youtube.com")) {
            if let Some(id) = url.split("/shorts/").nth(1).map(|s| s.split(['?', '/', '#']).next().unwrap_or("")).filter(|s| !s.is_empty()) {
                return load(self, &format!("https://www.youtube.com/watch?v={id}"));
            }
        }
        self.tabs[i].url = url;
        if !self.paused_sites().is_empty() {
            self.sync_rules(i); // moved between a paused and a blocked site
        }
        self.add_history(i, true);
        self.mark();
    }

    fn page_ipc(&mut self, i: usize, uri: &str, body: &str) {
        let Ok(m) = serde_json::from_str::<Value>(body) else { return };
        // tab url is only updated when a load finishes: a page that talks during load (onload focus) after a redirect
        // would look like another site, so re-read the committed url first
        if host_of(uri) != host_of(&self.tabs[i].url) {
            if let Some(u) = self.tabs[i].view.as_ref().and_then(|v| v.url().ok()) {
                self.tabs[i].url = u;
            }
        }
        let tab_host = host_of(&self.tabs[i].url);
        // only the page currently shown in this tab may talk to us (not an iframe of another site)
        if host_of(uri) != tab_host && !uri.starts_with("about:") {
            return;
        }
        match m["k"].as_str() {
            Some("meta") => {
                let fav = m["favicon"].as_str().filter(|f| f.starts_with("http")).map(String::from);
                if let Some(f) = &fav {
                    self.st["favicons"][&tab_host] = json!(f);
                }
                self.tabs[i].favicon = fav;
                self.mark();
            }
            Some("url") => {
                if let Some(u) = self.tabs[i].view.as_ref().and_then(|v| v.url().ok()) {
                    self.tabs[i].url = u;
                    self.add_history(i, true);
                    self.mark();
                }
                // SPA moved on after a sign-in (pushState / hash): offer to save, like a full page load
                if self.tabs[i].pending_pw.is_some() {
                    self.pw_offer(i);
                }
            }
            Some("dom") => self.inject_site_css(i),
            Some("badge") => {
                self.tabs[i].badge = m["n"].as_i64().unwrap_or(0);
                self.mark();
            }
            Some("capture") => {
                self.tabs[i].capturing = m["live"] == true;
                self.mark();
            }
            Some("find") => {
                if Some(i) == self.active() {
                    self.emit("find-result", json!({ "active": m["active"], "matches": m["matches"] }));
                }
            }
            Some("geo") => if let Some(req) = m["id"].as_u64() {
                let (tab, watch) = (self.tabs[i].id, m["watch"] == true);
                let origin = url::Url::parse(uri).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
                match self.st["sitePerms"][&origin]["geolocation"].as_str() {
                    Some("allow") => self.geo_start(tab, req, watch),
                    Some("block") => self.geo_reply(tab, req, &geo_denied()),
                    // one prompt per site, however many asks come in while it is open
                    _ => match self.geo_asks.values_mut().find(|(o, _)| *o == origin) {
                        Some((_, asks)) => asks.push((tab, req, watch)),
                        None => {
                            let id = self.geo_asks.keys().max().map_or(1, |k| k + 1);
                            self.geo_asks.insert(id, (origin, vec![(tab, req, watch)]));
                            self.emit("perm-request", json!({ "id": id, "host": tab_host, "kinds": ["geolocation"] }));
                        }
                    },
                }
            },
            Some("geoStop") => {
                let tab = self.tabs[i].id;
                self.geo_wait.retain(|w| w.0 != tab || m["id"].as_u64().is_some_and(|id| id != w.1));
            }
            Some("pw") => {
                let r = self.pw_page(i, uri, m["type"].as_str().unwrap_or(""), &m["arg"]);
                if let Some(v) = &self.tabs[i].view {
                    let _ = v.evaluate_script(&format!("window.__almacPwReply && __almacPwReply({},{})", m["id"], js_str(&r)));
                }
            }
            _ => {}
        }
    }

    fn geo_reply(&self, tab: u64, req: u64, r: &Value) {
        if let Some(v) = self.idx(tab).and_then(|i| self.tabs[i].view.as_ref()) {
            let _ = v.evaluate_script(&format!("window.__almacGeo && __almacGeo({req},{r})"));
        }
    }

    // WKWebView on macOS has no position source (only Safari gets one), so the location comes from CoreLocation
    fn geo_start(&mut self, tab: u64, req: u64, watch: bool) {
        use objc2_core_location::CLLocationManager;
        self.geo_reply(tab, req, &json!({ "wait": true })); // allowed: the page's timeout starts now
        self.geo_wait.push((tab, req, watch, 0.0));
        if self.geo_mgr.is_none() {
            let m = unsafe { CLLocationManager::new() };
            unsafe { m.requestWhenInUseAuthorization(); m.startUpdatingLocation() }; // macOS asks the user the first time
            self.geo_mgr = Some(m);
        }
        self.geo_poll();
    }

    // runs every second while a page waits for a location: sends each new fix, or the reason there is none
    fn geo_poll(&mut self) {
        use objc2_core_location::{CLAuthorizationStatus, CLLocationManager};
        let Some(m) = &self.geo_mgr else { return };
        let status = unsafe { m.authorizationStatus() };
        let off = !unsafe { CLLocationManager::locationServicesEnabled_class() } || status == CLAuthorizationStatus::Denied || status == CLAuthorizationStatus::Restricted;
        let r = if off {
            json!({ "code": 1, "message": "Location Services is off for Almac Browruster (System Settings › Privacy & Security › Location Services)" })
        } else if let Some(l) = unsafe { m.location() } {
            let (c, vacc) = unsafe { (l.coordinate(), l.verticalAccuracy()) };
            json!({ "timestamp": unsafe { l.timestamp().timeIntervalSince1970() } * 1000.0, "coords": {
                "latitude": c.latitude, "longitude": c.longitude, "accuracy": unsafe { l.horizontalAccuracy() },
                "altitude": (vacc > 0.0).then(|| unsafe { l.altitude() }), "altitudeAccuracy": (vacc > 0.0).then_some(vacc),
                "heading": null, "speed": null } })
        } else {
            return; // no fix yet
        };
        let ts = r["timestamp"].as_f64().unwrap_or(-1.0);
        for w in std::mem::take(&mut self.geo_wait) {
            if self.idx(w.0).is_none() { continue } // tab closed
            if w.3 != ts { self.geo_reply(w.0, w.1, &r) }
            if w.2 && !off { self.geo_wait.push((w.0, w.1, w.2, ts)) }
        }
        if self.geo_wait.is_empty() {
            if let Some(m) = self.geo_mgr.take() { unsafe { m.stopUpdatingLocation() } }
        }
    }

    // YouTube Shorts hiding and Boosts (own CSS & JS per site)
    fn inject_site_css(&self, i: usize) {
        let t = &self.tabs[i];
        let Some(v) = &t.view else { return };
        let host = host_of(&t.url);
        let mut css = String::new();
        if self.st["hideShorts"] == true && (host == "youtube.com" || host.ends_with(".youtube.com")) {
            css += SHORTS_CSS;
        }
        let b = &self.st["boosts"][host.trim_start_matches("www.")];
        if b["on"] != false {
            css += b["css"].as_str().unwrap_or("");
        }
        if self.st["adblock"] == true && (host == "youtube.com" || host.ends_with(".youtube.com")) {
            let _ = v.evaluate_script("document.documentElement.setAttribute('almac-skip-ads', '')"); // youtube.js skips ads only with it
        }
        if !css.is_empty() {
            let _ = v.evaluate_script(&format!("(() => {{ const s = document.createElement('style'); s.textContent = {}; (document.head || document.documentElement).append(s) }})()", js_str(&css)));
        }
        if b["on"] != false {
            if let Some(js) = b["js"].as_str().filter(|j| !j.trim().is_empty()) {
                let _ = v.evaluate_script(&format!("try {{ {js}\n }} catch (e) {{ console.error('Almac boost:', e) }}"));
            }
        }
    }

    // ---------- passwords ----------
    fn pw_origin(url: &str) -> String {
        url::Url::parse(url).ok().filter(|u| u.host_str().is_some()).map(|u| {
            let host = u.host_str().unwrap().trim_start_matches("www.").to_string();
            format!("{}://{}{}", u.scheme(), host, u.port().map(|p| format!(":{p}")).unwrap_or_default())
        }).unwrap_or_default()
    }
    fn pw_public(e: &Value) -> Value {
        let host = url::Url::parse(e["origin"].as_str().unwrap_or("")).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
        json!({ "id": e["id"], "origin": e["origin"], "host": host, "username": e["username"], "title": e["title"].as_str().unwrap_or(""), "group": e["group"].as_str().unwrap_or(""),
            "notes": e["notes"].as_str().unwrap_or(""), "hasOtp": e["otp"].as_str().is_some_and(|o| !o.is_empty()), "updated": e["updated"] })
    }
    fn pw_touch(&mut self) {
        self.pw_last_use = now();
    }
    fn pw_after_unlock(&mut self) {
        self.pw_touch();
        if let Some(v) = self.active().and_then(|i| self.tabs[i].view.as_ref()) {
            let _ = v.evaluate_script("window.__almacPwEvent && __almacPwEvent('pw-unlocked')");
        }
        self.mark();
    }
    fn pw_upsert(&mut self, e: &Value) -> Result<(), String> {
        let origin = Self::pw_origin(e["origin"].as_str().or(e["url"].as_str()).unwrap_or(""));
        let password = e["password"].as_str().unwrap_or("");
        if origin.is_empty() || password.is_empty() {
            return Err("URL and password are required".into());
        }
        let username = e["username"].as_str().unwrap_or("").to_string();
        let list = self.vault.entries();
        let found = list.iter().position(|x| e["id"].is_string() && x["id"] == e["id"]).or_else(|| list.iter().position(|x| x["origin"] == origin && x["username"] == username));
        let mut fields = json!({ "origin": origin, "username": username, "password": password, "updated": now() });
        for k in ["title", "notes", "otp"] {
            if e[k].is_string() {
                fields[k] = e[k].clone();
            }
        }
        if let Some(g) = e["group"].as_str() {
            fields["group"] = json!(g.trim().chars().take(100).collect::<String>());
        }
        match found {
            Some(k) => list[k].as_object_mut().unwrap().extend(fields.as_object().unwrap().clone()),
            None => {
                fields["id"] = json!(uid("k"));
                fields["created"] = json!(now());
                list.push(fields);
            }
        }
        Ok(())
    }
    fn pw_offer(&mut self, i: usize) {
        let Some(c) = self.tabs[i].pending_pw.take() else { return };
        if now() - c["ts"].as_f64().unwrap_or(0.0) > 60_000.0 {
            return;
        }
        let origin = c["origin"].as_str().unwrap_or("").to_string();
        let mut update = false;
        if self.vault.unlocked() {
            if self.vault.data["never"].as_array().is_some_and(|n| n.iter().any(|o| *o == origin)) {
                return;
            }
            let same = self.vault.entries().iter().find(|e| e["origin"] == origin && e["username"] == c["username"]).cloned();
            if same.as_ref().is_some_and(|s| s["password"] == c["password"]) {
                return;
            }
            update = same.is_some();
        }
        let mut c = c;
        c["group"] = self.profile(&self.tabs[i].profile_id).map(|p| p["name"].clone()).unwrap_or(json!(""));
        self.pw_seq += 1;
        let id = self.pw_seq;
        self.emit("pw-save", json!({ "id": id, "host": host_of(&origin), "username": c["username"], "password": c["password"], "update": update }));
        self.pending_pw.insert(id, c);
    }
    // messages from password-preload.js in the page; the origin comes from the tab's own URL, never from the page
    fn pw_page(&mut self, i: usize, uri: &str, ty: &str, arg: &Value) -> Value {
        let t = &self.tabs[i];
        if self.ephemeral(&t.profile_id) || !(uri.starts_with("https:") || host_of(uri) == "localhost") {
            return Value::Null;
        }
        let origin = Self::pw_origin(&t.url);
        let host = host_of(&origin);
        let active_shown = Some(i) == self.active() && self.window.is_focused();
        // exact origin (www. ignored), like the Electron version: per-site matching offered every *.company.co.id login
        let mine = |v: &mut vault::Vault| v.entries().iter().filter(|e| e["origin"] == origin).cloned().collect::<Vec<_>>();
        match ty {
            "query" => {
                if !self.vault.unlocked() {
                    return json!({ "locked": true, "setup": self.vault.exists(), "host": host });
                }
                let chosen = t.pw_chosen.as_ref().filter(|c| now() - c.1 < 600_000.0).map(|c| c.0.clone());
                let mut logins: Vec<Value> = mine(&mut self.vault).iter().map(|x| json!({ "id": x["id"], "username": x["username"], "chosen": chosen.as_deref() == x["id"].as_str() })).collect();
                logins.sort_by_key(|l| l["chosen"] != true);
                json!({ "locked": false, "setup": true, "host": host, "logins": logins })
            }
            "chose" => {
                if self.vault.unlocked() && mine(&mut self.vault).iter().any(|x| x["id"] == *arg) {
                    self.tabs[i].pw_chosen = Some((arg.as_str().unwrap_or("").into(), now()));
                }
                Value::Null
            }
            "user" => {
                self.tabs[i].pw_last_user = Some((origin, arg.as_str().unwrap_or("").chars().take(500).collect(), now()));
                Value::Null
            }
            "manager" => {
                self.emit("open-passwords", Value::Null);
                Value::Null
            }
            // shortcut: pages share the main JS world in WKWebView, so fill is limited to the visible tab of the focused window
            "fill" if active_shown && self.vault.unlocked() => {
                let x = mine(&mut self.vault).into_iter().find(|x| x["id"] == *arg);
                self.pw_touch();
                x.map(|x| json!({ "username": x["username"], "password": x["password"] })).unwrap_or(Value::Null)
            }
            "unlock" => {
                if active_shown {
                    self.emit("pw-unlock", Value::Null);
                }
                Value::Null
            }
            "generate" => json!(vault::generate(20)),
            "gone" => {
                if self.tabs[i].pending_pw.is_some() {
                    self.pw_offer(i);
                }
                Value::Null
            }
            "capture" => {
                let prev = t.pw_last_user.as_ref().filter(|u| u.0 == origin && now() - u.2 < 600_000.0).map(|u| u.1.clone()).unwrap_or_default();
                let username: String = arg["username"].as_str().filter(|u| !u.is_empty()).map(String::from).unwrap_or(prev).chars().take(500).collect();
                let password = arg["password"].as_str().unwrap_or("");
                if !password.is_empty() && password.len() <= 1000 {
                    self.tabs[i].pending_pw = Some(json!({ "origin": origin, "username": username, "password": password, "ts": now() }));
                }
                Value::Null
            }
            _ => Value::Null,
        }
    }

    // ---------- UI commands (window.almac.cmd) ----------
    fn cmd(&mut self, ty: &str, arg: Value) {
        let s = arg.as_str().unwrap_or("").to_string();
        let id = Self::arg_id(&arg["id"]).max(Self::arg_id(&arg));
        let tab = self.idx(id);
        let active = self.active();
        fn view_of(app: &App, active: Option<usize>) -> Option<&WebView> { active.and_then(|i| app.tabs[i].view.as_ref()) }
        match ty {
            "ready" => {
                self.mark();
                // one-off, from Terminal: open -a "Almac Browruster" --args --import-almac-cookies (once the UI can show the result)
                static IMPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if std::env::args().any(|a| a == "--import-almac-cookies") && !IMPORTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    self.import_almac_cookies();
                }
            }
            "navigate" => {
                let input = s.trim();
                let lower = input.to_lowercase();
                let page = ["almac:", "chrome:", "about:"].iter().find_map(|p| lower.strip_prefix(p)).map(|r| r.trim_start_matches('/').trim_end_matches('/').to_string());
                match page.as_deref().map(|p| p.split_once('/').unwrap_or((p, ""))) {
                    Some(("newtab", _)) => { self.new_tab(None, None, true, None); }
                    Some((name, sub)) if TAB_PAGES.iter().any(|(n, _)| *n == name) => self.open_page(&format!("{name}/{sub}"), true),
                    Some((name, _)) if INTERNAL_PAGES.contains(&name) => self.emit("chrome-page", json!(name)),
                    _ => { let u = self.to_url(input); self.go_to(u) }
                }
            }
            "newTab" => { let u = (!s.is_empty()).then(|| self.to_url(&s)); self.new_tab(u, None, true, None); }
            "open" => { self.new_tab(Some(s), None, true, None); }
            "openHere" => self.go_to(s),
            "openPage" => self.open_page(&s, false),
            "select" => if let Some(i) = tab { self.select(i) },
            "close" => if let Some(i) = tab { self.close_tab(i) },
            "back" => if let Some(v) = view_of(self, active) { let _ = v.go_back(); },
            "forward" => if let Some(v) = view_of(self, active) { let _ = v.go_forward(); },
            "reload" | "hardReload" | "reloadOrStop" => if let Some(v) = view_of(self, active) { let _ = v.reload(); },
            "reloadTab" => if let Some(v) = tab.and_then(|i| self.tabs[i].view.as_ref()) { let _ = v.reload(); },
            "switchProfile" => self.switch_profile(&s),
            "addProfile" => {
                let pid = format!("p{:x}", now() as u64);
                let name = arg["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Profile");
                let p = json!({ "id": pid, "name": name, "color": arg["color"].as_str().unwrap_or("#ffcd75"), "workspaces": [{ "id": uid("w"), "name": "Main" }] });
                let mut p = p;
                p["activeWs"] = p["workspaces"][0]["id"].clone();
                self.st["profiles"].as_array_mut().unwrap().push(p);
                self.st["activeProfile"] = json!(pid);
                self.new_tab(Some("https://accounts.google.com/".into()), Some(pid), true, None);
            }
            "removeProfile" => {
                if self.st["profiles"].as_array().unwrap().len() < 2 {
                    return;
                }
                let keys: Vec<String> = std::iter::once(s.clone()).chain(self.profile(&s).and_then(|p| p["containers"].as_array().cloned()).unwrap_or_default().iter().filter_map(|c| c["id"].as_str().map(|c| format!("{s}~{c}")))).collect();
                while let Some(i) = self.tabs.iter().position(|t| t.profile_id == s) {
                    self.sleep(i);
                    self.tabs.remove(i);
                }
                self.st["profiles"].as_array_mut().unwrap().retain(|p| p["id"] != s);
                self.history.retain(|h| h.p != s);
                self.reindex();
                self.hist_dirty.get_or_insert(now());
                self.bookmarks.retain(|b| b["p"] != s);
                self.bm_dirty.get_or_insert(now());
                remove_stores(keys);
                let first = self.st["profiles"][0]["id"].as_str().unwrap_or("").to_string();
                self.switch_profile(&first);
            }
            "profileUpdate" => {
                let pid = arg["id"].as_str().unwrap_or("").to_string();
                let Some(p) = self.profile_mut(&pid) else { return };
                if let Some(n) = arg["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) { p["name"] = json!(n.chars().take(24).collect::<String>()); }
                if let Some(c) = arg["color"].as_str().filter(|c| c.len() == 7 && c.starts_with('#')) { p["color"] = json!(c); }
                p["icon"] = json!(arg["icon"].as_str().unwrap_or(""));
                if let Some(m) = arg["tempAfter"].as_u64().filter(|m| [0, 5, 15, 30, 60].contains(m)) {
                    if p["ephemeral"] != true { if m > 0 { p["tempAfter"] = json!(m) } else { p.as_object_mut().unwrap().remove("tempAfter"); } }
                }
                if let Some(h) = arg["closeAfter"].as_u64().filter(|h| [0, 1, 6, 12, 24, 72, 168, 720].contains(h)) { p["closeAfter"] = json!(h); }
                self.mark();
            }
            "openPrivate" => {
                let pid = match self.st["profiles"].as_array().unwrap().iter().find(|p| p["ephemeral"] == true) {
                    Some(p) => p["id"].as_str().unwrap().to_string(),
                    None => {
                        let pid = uid("private");
                        let ws = uid("w");
                        self.st["profiles"].as_array_mut().unwrap().push(json!({ "id": pid, "name": "Private", "color": "#8b5cf6", "icon": "eye-off", "ephemeral": true, "workspaces": [{ "id": ws, "name": "Main" }], "activeWs": ws }));
                        pid
                    }
                };
                self.st["activeProfile"] = json!(pid);
                self.priv_seen = now();
                self.new_tab(arg.as_str().map(String::from), None, true, None);
            }
            "closePrivate" => self.close_private(),
            "openDisposable" => {
                let pid = self.active_profile();
                let c = (!self.ephemeral(&pid)).then(|| uid("tmp"));
                self.new_tab(arg.as_str().map(String::from), None, true, c);
            }
            "newTabIn" => {
                let c = if s == "tmp" { uid("tmp") } else { s.clone() };
                self.new_tab(None, None, true, Some(c));
            }
            "containerAdd" => {
                let pid = self.active_profile();
                let Some(p) = self.profile_mut(&pid) else { return };
                if p["ephemeral"] == true { return; }
                if !p["containers"].is_array() { p["containers"] = json!([]); }
                let n = p["containers"].as_array().unwrap().len();
                let name = arg["name"].as_str().map(str::trim).filter(|x| !x.is_empty()).map(String::from).unwrap_or(format!("Container {}", n + 1));
                let color = arg["color"].as_str().filter(|c| c.len() == 7).unwrap_or(TG_COLORS[n % TG_COLORS.len()]);
                p["containers"].as_array_mut().unwrap().push(json!({ "id": uid("c"), "name": name, "color": color }));
                self.mark();
            }
            "containerUpdate" => {
                let pid = self.active_profile();
                if let Some(c) = self.profile_mut(&pid).and_then(|p| p["containers"].as_array_mut()).and_then(|cs| cs.iter_mut().find(|c| c["id"] == arg["id"])) {
                    if let Some(n) = arg["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) { c["name"] = json!(n); }
                    if let Some(col) = arg["color"].as_str().filter(|c| c.len() == 7) { c["color"] = json!(col); }
                }
                self.mark();
            }
            "containerRemove" => {
                let pid = self.active_profile();
                while let Some(i) = self.tabs.iter().position(|t| t.profile_id == pid && t.container.as_deref() == Some(&s)) {
                    self.sleep(i);
                    self.tabs.remove(i);
                }
                if let Some(cs) = self.profile_mut(&pid).and_then(|p| p["containers"].as_array_mut()) { cs.retain(|c| c["id"] != s); }
                remove_stores(vec![format!("{pid}~{s}")]);
                match self.active() { Some(i) => self.select(i), None => self.layout_and_render() }
            }
            "reopenIn" => {
                let Some(i) = tab else { return };
                let c = arg["container"].as_str().map(|c| if c == "tmp" { uid("tmp") } else { c.to_string() });
                let (url, pid) = (self.tabs[i].url.clone(), self.tabs[i].profile_id.clone());
                let nid = self.new_tab(Some(url), Some(pid), false, c);
                let n = self.idx(nid).unwrap();
                let t = self.tabs.remove(n);
                let i = self.idx(id).unwrap();
                self.tabs.insert(i, t);
                self.close_tab(i + 1);
                if let Some(n) = self.idx(nid) { self.select(n) }
            }
            "setting" => self.setting(arg["key"].as_str().unwrap_or(""), &arg["value"]),
            "skin" => {
                if SKINS.iter().any(|(k, _)| *k == s) { self.st["skin"] = json!(s); self.apply_theme(); self.mark(); }
            }
            "theme" => {
                if self.st["skin"] != "classic" { return self.toast("This theme sets light/dark itself. Switch to Classic in Settings › Theme to use light/dark"); }
                let order = ["system", "light", "dark"];
                let k = order.iter().position(|o| self.st["theme"] == *o).unwrap_or(0);
                self.st["theme"] = json!(order[(k + 1) % 3]);
                self.apply_theme();
                self.mark();
            }
            "findOpen" => { self.find_open = true; self.layout_and_render(); }
            "find" => if let Some(v) = view_of(self, active) {
                let _ = v.evaluate_script(&format!("window.__almacFind && __almacFind({},{},{})", js_str(&arg["text"]), arg["forward"] != false, arg["next"] == true));
            },
            "findClose" => self.find_close(),
            "zoom" => {
                let Some(i) = active else { return };
                let host = host_of(&self.tabs[i].url);
                if host.is_empty() { return; }
                let cur = self.st["zoom"][&host].as_f64().unwrap_or(1.0);
                let dir = arg.as_i64().unwrap_or(0);
                let k = ZOOM_STEPS.iter().position(|z| *z >= cur - 0.001).unwrap_or(5) as i64;
                let next = if dir == 0 { 1.0 } else { ZOOM_STEPS[(k + dir).clamp(0, 12) as usize] };
                if let Some(v) = &self.tabs[i].view { let _ = v.zoom(next); }
                if next == 1.0 { self.st["zoom"].as_object_mut().map(|z| z.remove(&host)); } else { self.st["zoom"][&host] = json!(next); }
                self.mark();
            }
            "dlOpen" | "dlShow" => {
                if let Some(p) = self.downloads.iter().find(|d| d["id"] == s).and_then(|d| d["path"].as_str()) {
                    let mut c = std::process::Command::new("open");
                    if ty == "dlShow" { c.arg("-R"); }
                    let _ = c.arg(p).spawn();
                }
            }
            "dlOpenFolder" => { let _ = std::process::Command::new("open").arg(self.download_dir()).spawn(); }
            "dlCancel" | "dlPause" | "dlResume" => {
                let Some(d) = self.downloads.iter_mut().find(|d| d["id"] == s) else { return };
                let (url, state) = (d["url"].as_str().unwrap_or("").to_string(), d["state"].as_str().unwrap_or("").to_string());
                let next = match (ty, state.as_str()) {
                    ("dlCancel", "progressing" | "paused") => "cancelled",
                    ("dlPause", "progressing") => "paused",
                    ("dlResume", "paused") => "progressing",
                    _ => return,
                };
                d["state"] = json!(next);
                #[cfg(target_os = "macos")]
                match ty {
                    "dlCancel" => {
                        crate::dl::cancel(&url);
                        crate::dl::forget(&url);
                        if let Some(p) = d["path"].as_str() { let _ = std::fs::remove_file(p); } // half a file is useless, as in Chrome
                    }
                    "dlPause" => crate::dl::pause(&url),
                    _ => if !crate::dl::resume(&url) {
                        d["state"] = json!("interrupted");
                        self.toast("This download can't be resumed (the server doesn't allow it). Download it again.");
                    },
                }
                self.dl_dirty.get_or_insert(now());
                self.mark();
            }
            "dlRemove" => { self.downloads.retain(|d| d["id"] != s); self.dl_dirty.get_or_insert(now()); }
            "dlClear" => { self.downloads.retain(|d| d["state"] == "progressing"); self.dl_dirty.get_or_insert(now()); }
            "dlChooseDir" => {
                if let Some(d) = rfd::FileDialog::new().set_title("Download folder").set_directory(self.download_dir()).pick_folder() {
                    self.toast(&format!("Downloads now save to {}", d.display()));
                    self.st["dl"]["dir"] = json!(d);
                    self.mark();
                }
            }
            "splitWith" => {
                let (Some(a), Some(b)) = (self.idx(Self::arg_id(&arg["id"])), self.idx(Self::arg_id(&arg["other"]))) else { return };
                if a == b || is_internal(&self.tabs[a].url) || is_internal(&self.tabs[b].url) { return; }
                self.unsplit(a);
                self.unsplit(b);
                let home = self.engine().3.to_string();
                for x in [a, b] { if self.tabs[x].url.is_empty() { self.tabs[x].url = home.clone(); } }
                let g = uid("g");
                self.tabs[a].group = Some(g.clone());
                self.tabs[b].group = Some(g.clone());
                self.st["splitRatio"][&g] = json!(0.5);
                let bt = self.tabs.remove(b);
                let a = self.idx(Self::arg_id(&arg["id"])).unwrap();
                self.tabs.insert(a + 1, bt);
                self.select(a);
            }
            "splitNew" => {
                let home = self.engine().3.to_string();
                let b = self.new_tab(Some(home), None, false, None);
                self.cmd("splitWith", json!({ "id": id, "other": b }));
            }
            "unsplit" => if let Some(i) = tab { self.unsplit(i); self.layout_and_render(); },
            "splitRatio" => {
                if let Some(g) = active.and_then(|i| self.tabs[i].group.clone()) {
                    self.st["splitRatio"][&g] = json!(arg.as_f64().unwrap_or(0.5).clamp(0.2, 0.8));
                    self.layout_and_render();
                }
            }
            "pinTab" => {
                let Some(i) = tab.or(active) else { return };
                let t = &mut self.tabs[i];
                if t.url.is_empty() { return; }
                t.pinned = !t.pinned;
                t.pin_url = t.pinned.then(|| t.url.clone());
                self.mark();
            }
            "pinEdit" => {
                let Some(i) = tab else { return };
                if !self.tabs[i].pinned || arg["url"].as_str().is_none_or(|u| u.trim().is_empty()) { return; }
                let u = self.to_url(arg["url"].as_str().unwrap());
                self.tabs[i].pin_url = Some(u.clone());
                self.tabs[i].url = u.clone();
                if let Some(v) = &self.tabs[i].view { let _ = v.load_url(&u); }
                self.select(i);
            }
            "pinReset" => if let Some(i) = tab {
                if let Some(u) = self.tabs[i].pin_url.clone() {
                    self.tabs[i].url = u.clone();
                    if let Some(v) = &self.tabs[i].view { let _ = v.load_url(&u); }
                    self.select(i);
                }
            },
            "closePinned" => if let Some(i) = tab { self.tabs[i].pinned = false; self.close_tab(i) },
            "closeActive" => {
                let Some(i) = active else { return };
                if !self.tabs[i].pinned { return self.close_tab(i); }
                let (pid, ws) = (self.tabs[i].profile_id.clone(), self.tabs[i].ws_id.clone());
                let next = (0..self.tabs.len()).filter(|&x| x != i && self.tabs[x].profile_id == pid && self.tabs[x].ws_id == ws).max_by(|&a, &b| self.tabs[a].last_active.total_cmp(&self.tabs[b].last_active));
                let Some(n) = next else { return self.toast("This pinned tab stays. Right-click it to unpin or close") };
                self.unsplit(i);
                self.tabs[i].last_active = 0.0;
                self.select(n);
                if !self.tabs[i].awake { self.sleep(i); }
                self.toast("Pinned tab kept. Right-click it to unpin or close");
            }
            "awakeTab" => if let Some(i) = tab { self.tabs[i].awake = !self.tabs[i].awake; if self.tabs[i].awake { self.wake(i); } self.mark(); },
            "sleepTab" => if let Some(i) = tab.filter(|i| !self.shown.contains(&self.tabs[*i].id)) { self.sleep(i); self.mark(); },
            "sleepOthers" => {
                for i in 0..self.tabs.len() {
                    let t = &self.tabs[i];
                    if t.id != id && t.view.is_some() && !self.shown.contains(&t.id) && !t.awake && !t.capturing { self.sleep(i); }
                }
                self.mark();
            }
            "copyUrl" => if let Some(i) = tab { copy(&self.tabs[i].url) },
            "modalClose" => { self.modal_open = false; self.layout(); }
            "sidebarToggle" => {
                let pinned = self.st["sidebar"]["mode"] == "pinned";
                self.st["sidebar"]["mode"] = json!(if pinned { "hidden" } else { "pinned" });
                self.peeking = false;
                self.layout_and_render();
            }
            "sidebarWidth" => {
                self.st["sidebar"]["width"] = json!(arg.as_f64().unwrap_or(SIDEBAR).clamp(SIDEBAR_MIN, SIDEBAR_MAX).round());
                self.layout_and_render();
            }
            "bookmarkAddCurrent" => { self.bookmark_current(); }
            "bookmarkSave" => {
                if let Some(b) = self.bookmarks.iter_mut().find(|b| b["id"] == arg["id"]) {
                    if let Some(t) = arg["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) { b["title"] = json!(t); }
                    if b["folder"] != true {
                        if let Some(u) = arg["url"].as_str().map(str::trim).filter(|u| !u.is_empty()) {
                            b["url"] = json!(if u.contains(':') { u.to_string() } else { format!("https://{u}") });
                        }
                    }
                    if arg["path"].is_array() && b["path"] != arg["path"] {
                        b["path"] = arg["path"].clone();
                        b["order"] = json!(i64::MAX); // moved: goes to the end, see fix_orders
                    }
                }
                self.fix_orders();
                self.bookmarks_changed();
            }
            "folderAdd" => {
                let title = arg["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).unwrap_or("New folder");
                let path = if arg["path"].is_array() { arg["path"].clone() } else { json!([]) };
                let order = self.next_order();
                self.bookmarks.push(json!({ "id": uid("f"), "folder": true, "title": title, "path": path, "order": order, "p": self.active_profile() }));
                self.bookmarks_changed();
            }
            "folderRename" => {
                let new = arg["newTitle"].as_str().unwrap_or("").trim().to_string();
                let (title, path) = (arg["title"].clone(), arg["path"].as_array().cloned().unwrap_or_default());
                if new.is_empty() || title == new { return; }
                let pid = self.active_profile();
                let mut full = path.clone();
                full.push(title.clone());
                for b in self.bookmarks.iter_mut().filter(|b| b["p"] == pid) {
                    let bp = b["path"].as_array().cloned().unwrap_or_default();
                    if b["folder"] == true && b["title"] == title && bp == path { b["title"] = json!(new); }
                    else if bp.len() >= full.len() && bp[..full.len()] == full[..] {
                        let mut np = path.clone();
                        np.push(json!(new));
                        np.extend_from_slice(&bp[full.len()..]);
                        b["path"] = json!(np);
                    }
                }
                self.bookmarks_changed();
            }
            "folderRemove" => {
                let (title, path) = (arg["title"].clone(), arg["path"].as_array().cloned().unwrap_or_default());
                let pid = self.active_profile();
                let mut full = path.clone();
                full.push(title.clone());
                self.bookmarks.retain(|b| {
                    let bp = b["path"].as_array().cloned().unwrap_or_default();
                    b["p"] != pid || !((b["folder"] == true && b["title"] == title && bp == path) || (bp.len() >= full.len() && bp[..full.len()] == full[..]))
                });
                self.bookmarks_changed();
            }
            "bookmarkBarToggle" => { self.st["bookmarkBar"] = json!(self.st["bookmarkBar"] != true); self.layout_and_render(); }
            "bookmarkRemove" => { self.bookmarks.retain(|b| b["id"] != s); self.bookmarks_changed(); }
            "historyRemove" => { let pid = self.active_profile(); self.history.retain(|h| !(h.url == s && h.p == pid)); self.reindex(); self.hist_dirty.get_or_insert(now()); }
            "historyClear" => { let pid = self.active_profile(); self.history.retain(|h| h.p != pid); self.reindex(); self.hist_dirty.get_or_insert(now()); }
            "pwLock" => { self.vault.lock(); self.mark(); }
            "pwFillActive" => {
                let Some(v) = view_of(self, active) else { return };
                let _ = v.focus();
                let _ = v.evaluate_script(&format!("window.__almacPwEvent && __almacPwEvent('pw-autofill', {})", js_str(&arg.as_str())));
            }
            "reopenTab" => {
                let Some(c) = self.closed.pop() else { return };
                let pid = c["profileId"].as_str().unwrap_or("").to_string();
                if self.profile(&pid).is_none() { return self.cmd("reopenTab", Value::Null); }
                self.st["activeProfile"] = json!(pid);
                self.new_tab(c["url"].as_str().map(String::from), Some(pid), true, c["container"].as_str().map(String::from));
            }
            "errRetry" => {
                let Some(i) = active else { return };
                let Some(url) = self.tabs[i].load_error.take().and_then(|e| e["url"].as_str().map(String::from)) else { return };
                self.tabs[i].url = url.clone();
                match &self.tabs[i].view { Some(v) => { let _ = v.load_url(&url); } None => self.wake(i) }
                self.layout_and_render();
            }
            "errBack" => {
                let Some(i) = active else { return };
                self.tabs[i].load_error = None;
                match &self.tabs[i].view {
                    Some(v) => { let _ = v.go_back(); }
                    None => { self.tabs[i].url = self.new_tab_url(); }
                }
                self.layout_and_render();
            }
            "lookalikeProceed" => {
                let Some(i) = active else { return };
                if let Some(h) = self.tabs[i].load_error.as_ref().filter(|e| e["kind"] == "lookalike").and_then(|e| e["host"].as_str()) {
                    self.lookalike_ok.insert(h.to_string());
                    self.cmd("errRetry", Value::Null);
                }
            }
            "lookalikeGo" => {
                let Some(i) = active else { return };
                let Some(target) = self.tabs[i].load_error.as_ref().filter(|e| e["kind"] == "lookalike").and_then(|e| e["target"].as_str()).filter(|t| !t.is_empty()).map(String::from) else { return };
                self.tabs[i].load_error = None;
                self.go_to(format!("https://{target}"));
            }
            "httpProceed" => {
                let Some(i) = active else { return };
                if let Some(h) = self.tabs[i].load_error.as_ref().filter(|e| e["kind"] == "https").and_then(|e| e["host"].as_str()) {
                    self.http_allowed.insert(h.to_string());
                    self.cmd("errRetry", Value::Null);
                }
            }
            "certProceed" => {
                let Some(i) = active else { return };
                let Some((h, fp)) = self.tabs[i].load_error.as_ref().filter(|e| e["kind"] == "cert")
                    .and_then(|e| Some((e["host"].as_str()?.to_string(), e["fp"].as_str()?.to_string()))) else { return };
                #[cfg(target_os = "macos")]
                crate::tls::trust(&h, &fp);
                if arg == true {
                    self.st["certTrust"][&h] = json!(fp);
                    self.mark();
                }
                self.cmd("errRetry", Value::Null);
            }
            "allowHttp" => {
                let url = arg["url"].as_str().unwrap_or("");
                if let (Some(i), true) = (tab, url.starts_with("http:")) {
                    self.http_allowed.insert(host_of(url));
                    if let Some(v) = &self.tabs[i].view { let _ = v.load_url(url); }
                }
            }
            "screenshot" => match active.filter(|&i| self.tabs[i].view.is_some()) {
                Some(i) => self.screenshot(i),
                None => self.emit("toast", json!("Open a web page to take a screenshot")),
            },
            // framed screenshot drawn by ui-shim.js comes back as a PNG data URL
            "copyPng" => {
                use base64::Engine;
                let url = arg["png"].as_str().unwrap_or("");
                let Some(png) = base64::engine::general_purpose::STANDARD.decode(url.trim_start_matches("data:image/png;base64,")).ok().filter(|p| p.len() > 24) else {
                    return self.emit("toast", json!("Could not take the screenshot"));
                };
                let copied = copy_png(&png);
                // name comes from the page (local time): keep only safe file-name characters
                let name: String = arg["name"].as_str().unwrap_or("Screenshot.png").chars().filter(|c| c.is_alphanumeric() || " .-_()".contains(*c)).collect();
                let name = if name.ends_with(".png") && !name.starts_with('.') { name } else { "Screenshot.png".into() };
                let dir = screenshot_dir();
                let path = unique_path(&dir, &name);
                let saved = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &png)).is_ok();
                if !saved || !copied {
                    self.emit("toast", json!(match (saved, copied) { (false, true) => "Copied, but could not save to the screenshot folder", (true, false) => "Saved, but could not copy to the clipboard", _ => "Could not save or copy the screenshot" }));
                }
                if saved {
                    let _ = std::process::Command::new("afplay").arg("/System/Library/Components/CoreAudio.component/Contents/SharedSupport/SystemSounds/system/Screen Capture.aif").spawn();
                    self.show_shot(arg["thumb"].as_str().filter(|t| t.starts_with("data:image/jpeg;base64,")).unwrap_or(""), path, &png);
                }
            }
            "adblockSite" => if let Some(i) = active {
                let host = host_of(&self.tabs[i].url).trim_start_matches("www.").to_string();
                if host.is_empty() || is_internal(&self.tabs[i].url) { return; }
                let mut list = self.paused_sites();
                let paused = !list.contains(&host);
                if paused { list.push(host.clone()) } else { list.retain(|h| *h != host) }
                self.st["adblockPaused"] = json!(list);
                self.mark();
                self.rebuild_views(|h| h == host || h.ends_with(&format!(".{host}")));
                self.emit("toast", json!(if paused { format!("Ad blocker paused on {host}") } else { format!("Ad blocker back on for {host}") }));
            },
            "pip" => if let Some(v) = view_of(self, active) {
                let _ = v.evaluate_script("(() => { if (document.pictureInPictureElement) return document.exitPictureInPicture(); const v = [...document.querySelectorAll('video')].filter(v => v.readyState > 0).sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight)[0]; if (v) (v.requestPictureInPicture ? v.requestPictureInPicture() : v.webkitSetPresentationMode('picture-in-picture')) })()");
            },
            "focusStart" => {
                let mins = arg.as_f64().unwrap_or(25.0).clamp(1.0, 240.0);
                self.st["focus"]["until"] = json!(now() + mins * 60_000.0);
                *self.focus.lock().unwrap() = (self.st["focus"]["until"].as_f64().unwrap(), self.focus_sites());
                self.mark();
            }
            "focusStop" => { self.st["focus"]["until"] = json!(0); *self.focus.lock().unwrap() = (0.0, vec![]); self.mark(); }
            "devtools" | "devConsole" | "devInspect" => if let Some(v) = view_of(self, active) { v.open_devtools() },
            "print" => if let Some(v) = view_of(self, active) { let _ = v.print(); },
            "translate" => {
                let Some(u) = active.map(|i| self.tabs[i].url.clone()).filter(|u| u.starts_with("http")) else { return };
                let lang = std::env::var("LANG").ok().and_then(|l| l.get(..2).map(String::from)).unwrap_or("en".into());
                self.go_to(format!("https://translate.google.com/translate?sl=auto&tl={lang}&u={}", url::form_urlencoded::byte_serialize(u.as_bytes()).collect::<String>()));
            }
            "reader" => if let Some(v) = view_of(self, active) {
                // WebKit reader-style view: keep the main article, drop everything else
                let _ = v.evaluate_script("(() => { const a = document.querySelector('article, main, [role=main]'); if (!a) return; const c = a.cloneNode(true); document.body.replaceChildren(c); const s = document.createElement('style'); s.textContent = 'body{max-width:720px;margin:40px auto;padding:0 20px;font:19px/1.6 -apple-system,Georgia,serif} img,video{max-width:100%;height:auto} nav,aside,footer,form,iframe{display:none!important}'; document.head.append(s) })()");
            },
            "muteTab" => {
                let Some(i) = tab.or(active) else { return };
                self.tabs[i].muted = !self.tabs[i].muted;
                if let Some(v) = &self.tabs[i].view {
                    let _ = v.evaluate_script(&format!("document.querySelectorAll('video, audio').forEach(m => m.muted = {})", self.tabs[i].muted));
                }
                self.mark();
            }
            "tabStep" => {
                let list = self.ws_tabs();
                if list.len() < 2 { return; }
                let k = list.iter().position(|&x| Some(x) == active).unwrap_or(0) as i64;
                let n = (k + arg.as_i64().unwrap_or(1)).rem_euclid(list.len() as i64) as usize;
                self.select(list[n]);
            }
            "tabIndex" => {
                let list = self.ws_tabs();
                let n = arg.as_u64().unwrap_or(1) as usize;
                if let Some(&t) = if n == 9 { list.last() } else { list.get(n.saturating_sub(1)) } { self.select(t) }
            }
            "tgNew" => {
                let Some(i) = tab else { return };
                let used: Vec<Value> = self.st["tabGroups"].as_object().map(|g| g.values().map(|g| g["color"].clone()).collect()).unwrap_or_default();
                let color = TG_COLORS.iter().find(|c| !used.contains(&json!(c))).unwrap_or(&TG_COLORS[0]);
                let gid = uid("tg");
                self.st["tabGroups"][&gid] = json!({ "name": "", "color": color, "collapsed": false });
                self.tabs[i].tg = Some(gid);
                self.mark();
            }
            "tgAdd" => {
                let gid = arg["gid"].as_str().unwrap_or("").to_string();
                let Some(i) = tab.filter(|_| self.st["tabGroups"].get(&gid).is_some()) else { return };
                let mut t = self.tabs.remove(i);
                t.tg = Some(gid.clone());
                let last = self.tabs.iter().rposition(|x| x.tg.as_deref() == Some(&gid)).map(|x| x + 1).unwrap_or(0);
                self.tabs.insert(last, t);
                self.mark();
            }
            "tabReorder" => {
                let (Some(a), Some(b)) = (tab, self.idx(Self::arg_id(&arg["target"]))) else { return };
                if a == b || self.tabs[a].pinned || self.tabs[b].pinned { return; }
                let target = self.tabs[b].id;
                let tg = self.tabs[b].tg.clone();
                let mut t = self.tabs.remove(a);
                t.tg = tg;
                let b = self.idx(target).unwrap();
                self.tabs.insert(b + (arg["after"] == true) as usize, t);
                self.mark();
            }
            "tgRemove" => if let Some(i) = tab { self.tabs[i].tg = None; self.mark() },
            "tgUpdate" => {
                let g = &mut self.st["tabGroups"][arg["gid"].as_str().unwrap_or("")];
                if !g.is_object() { return; }
                if let Some(n) = arg["name"].as_str() { g["name"] = json!(n.trim().chars().take(30).collect::<String>()); }
                if TG_COLORS.iter().any(|c| arg["color"] == *c) { g["color"] = arg["color"].clone(); }
                if arg["collapsed"].is_boolean() { g["collapsed"] = arg["collapsed"].clone(); }
                self.mark();
            }
            "tgUngroup" => { for t in self.tabs.iter_mut().filter(|t| t.tg.as_deref() == Some(&s)) { t.tg = None; } self.mark(); }
            "tgClose" => {
                while let Some(i) = self.tabs.iter().position(|t| t.tg.as_deref() == Some(&s) && !t.pinned) { self.close_tab(i); }
            }
            "boostSave" => {
                let host = arg["host"].as_str().unwrap_or("").to_string();
                let (css, js) = (arg["css"].as_str().unwrap_or(""), arg["js"].as_str().unwrap_or(""));
                if host.is_empty() { return; }
                if css.trim().is_empty() && js.trim().is_empty() { self.st["boosts"].as_object_mut().map(|b| b.remove(&host)); }
                else { self.st["boosts"][&host] = json!({ "css": css.chars().take(100_000).collect::<String>(), "js": js.chars().take(100_000).collect::<String>(), "on": arg["on"] != false }); }
                for t in &self.tabs { if host_of(&t.url).trim_start_matches("www.") == host { if let Some(v) = &t.view { let _ = v.reload(); } } }
                self.mark();
            }
            "boostZap" => self.toast("Zap is not available in this version yet. Add a CSS rule in Boost This Site (⌘⌥K)"),
            // only location asks go through our prompt; WebKit handles camera/mic and sign-in itself
            "permAnswer" if arg["id"].as_u64().is_some_and(|id| self.ext_asks.contains_key(&id)) => {
                let (origin, url) = self.ext_asks.remove(&arg["id"].as_u64().unwrap()).unwrap();
                let allow = arg["allow"] == true;
                if arg["remember"] == true {
                    self.st["sitePerms"][&origin]["openExternal"] = json!(if allow { "allow" } else { "block" });
                    self.mark();
                }
                if allow { launch(&url) }
            }
            "permAnswer" => if let Some((origin, asks)) = arg["id"].as_u64().and_then(|id| self.geo_asks.remove(&id)) {
                let allow = arg["allow"] == true;
                if arg["remember"] == true {
                    self.st["sitePerms"][&origin]["geolocation"] = json!(if allow { "allow" } else { "block" });
                    self.mark();
                }
                for (tab, req, watch) in asks {
                    if allow { self.geo_start(tab, req, watch) } else { self.geo_reply(tab, req, &geo_denied()) }
                }
            },
            "sitePerm" | "authAnswer" => {}
            "clearCache" | "clearCookies" | "clearAll" => {
                let pid = self.active_profile();
                if let Some(v) = self.tabs.iter().find(|t| t.profile_id == pid && t.view.is_some()).and_then(|t| t.view.as_ref()) {
                    let _ = v.clear_all_browsing_data(); // shortcut: WKWebView clears the whole profile store (cache + cookies) in one call
                } else {
                    remove_stores(vec![pid.clone()]);
                }
                if ty == "clearAll" { self.history.retain(|h| h.p != pid); self.reindex(); self.hist_dirty.get_or_insert(now()); }
                for t in self.tabs.iter().filter(|t| t.profile_id == pid) { if let Some(v) = &t.view { let _ = v.reload(); } }
                self.toast("Browsing data cleared");
                self.mark();
            }
            "whatsNew" => self.emit("whats-new", whats_new()),
            "passwords" => {
                if let Some(h) = active.map(|i| host_of(&self.tabs[i].url)) { copy(h.trim_start_matches("www.")); }
                let _ = std::process::Command::new("open").arg("/System/Applications/Passwords.app").spawn();
            }
            "backup" => self.backup(),
            "webStore" | "extPin" | "extToggle" | "extOptions" | "extRemove" | "extLoadUnpacked" | "extReload" =>
                self.toast("Chrome extensions need Chromium. The Rust version uses the system WebKit, so extensions are not available"),
            "music" | "petOut" | "petFeed" | "petLedges" | "petFeedEnd" | "screenPick" | "screenAccess" | "glanceClose" | "glanceExpand" | "glanceCopy" => {}
            "openScreenSettings" => { let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture").spawn(); }
            "setDefaultBrowser" => self.toast("Set Almac as default browser in System Settings › Desktop & Dock › Default web browser"),
            "updateCheck" => self.update_check(true),
            "updateCheckOpen" => { self.update_check(true); self.emit("open-update", Value::Null); }
            "updateDownload" | "updateInstall" => self.update_download(),
            "viewSource" => if let Some(v) = view_of(self, active) {
                let _ = v.evaluate_script("(() => { const t = document.documentElement.outerHTML; document.open(); document.write('<pre style=\"white-space:pre-wrap;font:12px monospace\"></pre>'); document.close(); document.querySelector('pre').textContent = t })()");
            },
            "savePage" => if let Some(v) = view_of(self, active) {
                let name = active.map(|i| self.tabs[i].title.replace(['/', ':', '*', '?', '"', '<', '>', '|'], "_")).unwrap_or_default();
                if let Some(path) = rfd::FileDialog::new().set_title("Save page").set_directory(self.download_dir()).set_file_name(format!("{}.html", if name.is_empty() { "page" } else { &name })).save_file() {
                    let p = self.proxy.clone();
                    let _ = v.evaluate_script_with_callback("document.documentElement.outerHTML", move |html| {
                        let html: String = serde_json::from_str(&html).unwrap_or_default();
                        let msg = match std::fs::write(&path, html) { Ok(_) => "Page saved".to_string(), Err(e) => format!("Save failed: {e}") };
                        let _ = p.send_event(Ev::Toast(msg));
                    });
                }
            },
            _ => {}
        }
    }

    fn next_order(&self) -> i64 {
        self.bookmarks.iter().filter_map(|b| b["order"].as_i64()).max().unwrap_or(-1) + 1
    }
    fn fix_orders(&mut self) {
        let next = self.bookmarks.iter().filter_map(|b| b["order"].as_i64()).filter(|o| *o != i64::MAX).max().unwrap_or(-1) + 1;
        for b in self.bookmarks.iter_mut().filter(|b| b["order"] == i64::MAX) {
            b["order"] = json!(next);
        }
    }
    fn bookmarks_changed(&mut self) {
        self.bookmarks_version += 1;
        self.bm_dirty.get_or_insert(now());
        self.mark();
    }
    fn bookmark_current(&mut self) -> Value {
        let Some(i) = self.active() else { return Value::Null };
        let t = &self.tabs[i];
        if t.url.is_empty() || self.ephemeral(&t.profile_id) {
            return Value::Null;
        }
        if let Some(b) = self.bookmarks.iter().find(|b| b["p"] == t.profile_id && b["folder"] != true && b["url"] == t.url) {
            let mut b = b.clone();
            b["added"] = json!(false);
            return b;
        }
        let b = json!({ "id": uid("b"), "url": t.url, "title": if t.title.is_empty() { &t.url } else { &t.title }, "path": [], "order": self.next_order(), "ts": now(), "p": t.profile_id });
        self.bookmarks.push(b.clone());
        self.bookmarks_changed();
        let mut b = b;
        b["added"] = json!(true);
        b
    }

    fn close_private(&mut self) {
        let Some(pid) = self.st["profiles"].as_array().unwrap().iter().find(|p| p["ephemeral"] == true).and_then(|p| p["id"].as_str()).map(String::from) else { return };
        while let Some(i) = self.tabs.iter().position(|t| t.profile_id == pid) {
            self.unsplit(i);
            self.sleep(i);
            self.tabs.remove(i);
        }
        self.downloads.retain(|d| d["p"] != pid);
        self.st["profiles"].as_array_mut().unwrap().retain(|p| p["id"] != pid);
        let first = self.st["profiles"][0]["id"].as_str().unwrap_or("").to_string();
        self.switch_profile(&first);
    }

    fn setting(&mut self, key: &str, value: &Value) {
        let b = value.as_bool().unwrap_or(false);
        let n = value.as_u64().unwrap_or(u64::MAX);
        match key {
            "searchEngine" if ENGINES.iter().any(|e| *value == e.0) => self.st["searchEngine"] = value.clone(),
            "newTabPage" if *value == "almac" || *value == "engine" => self.st["newTabPage"] = value.clone(),
            "bookmarkBar" => { self.st["bookmarkBar"] = json!(b); self.layout(); }
            "sleepAfter" if [0, 5, 10, 30, 60].contains(&n) => self.st["sleepAfter"] = json!(n),
            "blockJavaScript" => {
                self.st["blockJavaScript"] = json!(b);
                for i in 0..self.tabs.len() { self.sleep(i); } // the setting applies when a page is created
                self.layout();
            }
            "cookiePolicy" if ["allow", "block_third_party", "block_all"].iter().any(|v| value == v) => self.st["cookiePolicy"] = value.clone(),
            "doNotTrack" | "httpsOnly" | "stripTracking" => self.st[key] = json!(b),
            "dlMode" if ["auto", "last", "ask"].iter().any(|v| value == v) => self.st["dl"]["mode"] = value.clone(),
            "dlDirReset" => self.st["dl"]["dir"] = json!(""),
            "pwLockAfter" if [1, 5, 15, 60].contains(&n) => self.st["pwLockAfter"] = json!(n),
            "hideShorts" => {
                self.st["hideShorts"] = json!(b);
                for t in &self.tabs { if host_of(&t.url).ends_with("youtube.com") { if let Some(v) = &t.view { let _ = v.reload(); } } }
            }
            "adblock" => { self.st["adblock"] = json!(b); self.apply_rules(); self.rebuild_views(|_| true); }
            "privateWipeAfter" if [0, 15, 30, 60].contains(&n) => self.st["privateWipeAfter"] = json!(n),
            "focusSites" => if let Some(a) = value.as_array() {
                let mut sites: Vec<String> = vec![];
                for s in a.iter().filter_map(|s| s.as_str()) {
                    let s = s.trim().to_lowercase();
                    let s = s.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").split('/').next().unwrap_or("").to_string();
                    if !s.is_empty() && !sites.contains(&s) { sites.push(s); }
                }
                sites.truncate(100);
                self.st["focus"]["sites"] = json!(sites);
                self.focus.lock().unwrap().1 = self.focus_sites();
            },
            _ => {}
        }
        self.mark();
    }

    fn backup(&mut self) {
        let Some(dir) = rfd::FileDialog::new().set_title("Choose where to save the backup").set_directory(dirs::document_dir().unwrap_or_default()).pick_folder() else { return };
        self.save_all();
        let dest = unique_path(&dir, &format!("Almac Backup {}", day_key(now())));
        if std::fs::create_dir_all(&dest).is_err() { return self.toast("Backup failed: cannot create the folder"); }
        for f in ["state.json", "history.json", "bookmarks.json", "downloads.json"] { let _ = std::fs::copy(self.data.join(f), dest.join(f)); }
        let _ = std::fs::copy(&self.vault.file, dest.join("passwords.vault"));
        self.toast(&format!("Backup saved to {}", dest.display()));
        let _ = std::process::Command::new("open").arg("-R").arg(&dest).spawn();
    }

    // ---------- UI queries (window.almac.ask) -> Some = answered now, None = answered later from a thread ----------
    fn ask(&mut self, id: u64, ty: &str, arg: Value) -> Option<Result<Value, String>> {
        let s = arg.as_str().unwrap_or("").trim().to_lowercase();
        let pid = self.active_profile();
        let needs_vault = ty.starts_with("pw") && !["pwSetup", "pwUnlock", "pwUnlockTouch", "pwTouchId", "pwChange", "pwSite", "pwGenerate", "pwAnswer", "pwExport"].contains(&ty)
            || ty.starts_with("device");
        if needs_vault {
            if !self.vault.unlocked() { return Some(Err("Passwords are locked".into())); }
            self.pw_touch();
        }
        let r = match ty {
            "history" => json!(self.history.iter().filter(|h| h.p == pid && (s.is_empty() || format!("{} {}", h.title, h.url).to_lowercase().contains(&s)))
                .cloned().collect::<Vec<_>>().tap_sort_ts().into_iter().take(300).collect::<Vec<_>>()),
            "bookmarks" => {
                let mut v: Vec<Value> = self.bookmarks.iter().filter(|b| b["p"] == pid && (s.is_empty() || format!("{} {} {}", b["title"].as_str().unwrap_or(""), b["url"].as_str().unwrap_or(""), b["path"]).to_lowercase().contains(&s))).cloned().collect();
                v.sort_by_key(|b| b["order"].as_i64().unwrap_or(0));
                for b in v.iter_mut() { b["icon"] = self.st["favicons"][host_of(b["url"].as_str().unwrap_or(""))].clone(); }
                json!(v)
            }
            "allTabs" => json!(self.tabs.iter().filter(|t| t.profile_id == pid).map(|t| json!({ "id": t.id, "title": if t.title.is_empty() { if t.url.is_empty() { "New tab" } else { &t.url } } else { &t.title }, "url": t.url, "favicon": t.favicon })).collect::<Vec<_>>()),
            "stats" => json!((0..7).map(|i| { let k = day_key(now() - (6 - i) as f64 * 86_400_000.0); json!({ "day": k, "n": self.st["stats"][&k].as_u64().unwrap_or(0) }) }).collect::<Vec<_>>()),
            "bookmarkCurrent" => self.bookmark_current(),
            "boostGet" => {
                let host = self.active().map(|i| host_of(&self.tabs[i].url).trim_start_matches("www.").to_string()).unwrap_or_default();
                if host.is_empty() { Value::Null } else {
                    let mut b = json!({ "host": host, "css": "", "js": "", "on": true });
                    if let Some(o) = self.st["boosts"][&host].as_object() { b.as_object_mut().unwrap().extend(o.clone()); }
                    b
                }
            }
            "downloads" => json!(self.downloads.iter().rev().filter(|d| d["p"] == pid).cloned().collect::<Vec<_>>()),
            "importSources" => json!([]),
            "importRun" => return Some(Err("Import is not available in the Rust version yet".into())),
            "shortcuts" => shortcuts(),
            "cover" | "modalOpen" | "peek" => {
                let on = arg != false;
                match ty { "cover" => self.covered = on, "peek" => self.peeking = on, _ => self.modal_open = true }
                self.layout();
                json!([]) // no page screenshot: the UI shows its own background behind the modal
            }
            "suggest" => {
                let q = arg.as_str().unwrap_or("").trim().to_string();
                if q.is_empty() { return Some(Ok(json!({ "bookmarks": [], "history": [], "search": [] }))); }
                let lq = q.to_lowercase();
                let hit = |t: &str, u: &str| format!("{t} {u}").to_lowercase().contains(&lq);
                let marks: Vec<Value> = self.bookmarks.iter().filter(|b| b["p"] == pid && b["folder"] != true && hit(b["title"].as_str().unwrap_or(""), b["url"].as_str().unwrap_or(""))).take(3).map(|b| json!({ "url": b["url"], "title": b["title"] })).collect();
                let mut hist: Vec<&Hist> = self.history.iter().filter(|h| h.p == pid && hit(&h.title, &h.url) && !marks.iter().any(|b| b["url"] == h.url)).collect();
                hist.sort_by(|a, b| b.n.cmp(&a.n).then(b.ts.total_cmp(&a.ts)));
                let hist: Vec<Value> = hist.into_iter().take(4).map(|h| json!({ "url": h.url, "title": h.title })).collect();
                let suggest = self.engine().4;
                let p = self.proxy.clone();
                std::thread::spawn(move || {
                    let mut search: Vec<Value> = vec![];
                    if !suggest.is_empty() {
                        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_millis(1500))).build().into();
                        let url = format!("{suggest}{}", url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>());
                        if let Ok(v) = agent.get(&url).call().and_then(|mut r| r.body_mut().read_to_string()).map(|t| serde_json::from_str::<Value>(&t).unwrap_or_default()) {
                            search = v[1].as_array().cloned().unwrap_or_default().into_iter().filter(|s| s.as_str().is_some_and(|s| s.to_lowercase() != lq)).take(5).collect();
                        }
                    }
                    let _ = p.send_event(Ev::Reply(id, Ok(json!({ "bookmarks": marks, "history": hist, "search": search }))));
                });
                return None;
            }
            "tool" => {
                let kind = arg["kind"].as_str().unwrap_or("").to_string();
                let input: String = arg["arg"].as_str().unwrap_or("").trim().chars().take(100_000).collect();
                let p = self.proxy.clone();
                std::thread::spawn(move || { let _ = p.send_event(Ev::Reply(id, tool(&kind, &input))); });
                return None;
            }
            "siteInfo" | "requestLog" | "certTrust" => Value::Null,
            // ---- passwords ----
            "pwSetup" => {
                let pw = arg.as_str().unwrap_or("");
                if pw.chars().count() < 8 { return Some(Err("Master password must be at least 8 characters".into())); }
                // PBKDF2 600k takes ~0.3 s: fine on the UI thread (one-off, user is waiting for it)
                if let Err(e) = self.vault.setup(pw) { return Some(Err(e)); }
                self.pw_after_unlock();
                json!(true)
            }
            "pwUnlock" => { let ok = self.vault.unlock(arg.as_str().unwrap_or("")); if ok { self.pw_after_unlock(); } json!(ok) }
            "pwUnlockTouch" | "pwTouchId" => json!(false),
            "pwChange" => {
                let new = arg["newPassword"].as_str().unwrap_or("");
                if new.chars().count() < 8 { return Some(Err("Master password must be at least 8 characters".into())); }
                let ok = self.vault.change_password(arg["oldPassword"].as_str().unwrap_or(""), new);
                if ok { self.pw_after_unlock(); }
                json!(ok)
            }
            "pwList" => {
                let mut v: Vec<Value> = self.vault.entries().iter().filter(|e| s.is_empty() || [&e["origin"], &e["username"], &e["title"], &e["group"]].iter().map(|x| x.as_str().unwrap_or("")).collect::<Vec<_>>().join(" ").to_lowercase().contains(&s)).cloned().collect();
                v.sort_by(|a, b| a["origin"].as_str().cmp(&b["origin"].as_str()).then(a["username"].as_str().cmp(&b["username"].as_str())));
                json!(v.iter().map(Self::pw_public).collect::<Vec<_>>())
            }
            "pwNever" => { let mut n: Vec<Value> = self.vault.data["never"].as_array().cloned().unwrap_or_default(); n.sort_by(|a, b| a.as_str().cmp(&b.as_str())); json!(n) }
            "pwSite" => {
                let url = self.active().map(|i| self.tabs[i].url.clone()).unwrap_or_default();
                if !self.vault.unlocked() || !url.starts_with("http") { json!({ "host": "", "logins": [] }) } else {
                    let o = Self::pw_origin(&url);
                    json!({ "host": host_of(&o), "logins": self.vault.entries().iter().filter(|e| e["origin"] == o).map(Self::pw_public).collect::<Vec<_>>() })
                }
            }
            "pwNeverRemove" => { if let Some(n) = self.vault.data["never"].as_array_mut() { n.retain(|o| *o != arg); } return Some(self.vault.save().map(|_| Value::Null)); }
            "pwReveal" => self.vault.entries().iter().find(|e| e["id"] == arg).map(|e| e["password"].clone()).unwrap_or(Value::Null),
            "pwCopy" => {
                let Some(e) = self.vault.entries().iter().find(|e| e["id"] == arg["id"]).cloned() else { return Some(Ok(json!(false))) };
                let user = arg["field"] == "username";
                let v = e[if user { "username" } else { "password" }].as_str().unwrap_or("").to_string();
                copy(&v);
                if !user {
                    // clear the copied password after 30 s, unless the user copied something else meanwhile
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(30));
                        if let Ok(mut c) = arboard::Clipboard::new() { if c.get_text().ok().as_deref() == Some(&v) { let _ = c.clear(); } }
                    });
                }
                json!(true)
            }
            "pwSave" => { if let Err(e) = self.pw_upsert(&arg) { return Some(Err(e)); } return Some(self.vault.save().map(|_| json!(true))); }
            "pwDelete" => return Some(self.vault.remove(arg.as_str().unwrap_or("")).map(|_| json!(true))),
            "pwPatch" => {
                let field = arg["field"].as_str().unwrap_or("");
                if !["title", "username", "password", "notes", "group", "origin"].contains(&field) { return Some(Ok(json!(false))); }
                let mut value: String = arg["value"].as_str().unwrap_or("").chars().take(if field == "notes" { 5000 } else { 1000 }).collect();
                if field == "origin" {
                    value = Self::pw_origin(&if value.contains("://") { value } else { format!("https://{value}") });
                    if value.is_empty() { return Some(Err("Invalid website".into())); }
                }
                if field == "password" && value.is_empty() { return Some(Err("Password cannot be empty".into())); }
                if field != "password" && field != "notes" { value = value.trim().to_string(); }
                let Some(e) = self.vault.entries().iter_mut().find(|e| e["id"] == arg["id"]) else { return Some(Ok(json!(false))) };
                e[field] = json!(value);
                e["updated"] = json!(now());
                let out = Self::pw_public(e);
                return Some(self.vault.save().map(|_| out));
            }
            "pwMove" => {
                let to = arg.as_str().unwrap_or("");
                let dir = match to {
                    "local" => self.data.clone(),
                    "pick" => match rfd::FileDialog::new().set_title("Choose a folder for Almac Passwords (e.g. inside Google Drive)").pick_folder() { Some(d) => d, None => return Some(Ok(Value::Null)) },
                    _ => return Some(Err("Google Drive for Desktop: choose its folder with \"Choose folder…\"".into())),
                };
                let dest = dir.join("passwords.vault");
                if dest == self.vault.file { return Some(Ok(Value::Null)); }
                self.vault.lock();
                if !dest.exists() && self.vault.file.exists() {
                    if std::fs::copy(&self.vault.file, &dest).is_err() { return Some(Err("Could not copy the vault to that folder".into())); }
                }
                self.st["pwDir"] = json!(if to == "local" { String::new() } else { dir.display().to_string() });
                self.vault = vault::Vault::new(dest);
                self.mark();
                self.st["pwDir"].clone()
            }
            "pwGenerate" => json!(vault::generate(20)),
            "pwAnswer" => {
                let pid_ = arg["id"].as_u64().unwrap_or(0);
                let Some(c) = self.pending_pw.get(&pid_).cloned() else { return Some(Ok(json!(false))) };
                let action = arg["action"].as_str().unwrap_or("");
                if action != "skip" && !self.vault.unlocked() { return Some(Ok(json!("locked"))); }
                self.pending_pw.remove(&pid_);
                match action {
                    "never" => { let o = c["origin"].clone(); if let Some(n) = self.vault.data["never"].as_array_mut() { if !n.contains(&o) { n.push(o) } } }
                    "save" => {
                        let user: String = arg["username"].as_str().unwrap_or(c["username"].as_str().unwrap_or("")).trim().chars().take(500).collect();
                        let pw = arg["password"].as_str().filter(|p| !p.is_empty()).unwrap_or(c["password"].as_str().unwrap_or(""));
                        let is_new = !self.vault.entries().iter().any(|e| e["origin"] == c["origin"] && e["username"] == user);
                        let mut e = json!({ "origin": c["origin"], "username": user, "password": pw.chars().take(1000).collect::<String>() });
                        if is_new { e["group"] = c["group"].clone(); }
                        if let Err(err) = self.pw_upsert(&e) { return Some(Err(err)); }
                    }
                    _ => return Some(Ok(json!(false))),
                }
                self.pw_touch();
                return Some(self.vault.save().map(|_| json!(true)));
            }
            "deviceSave" => {
                let key = arg["host"].as_str().unwrap_or("").to_lowercase().trim_start_matches("www.").to_string();
                if key.is_empty() { return Some(Err("Host is required".into())); }
                let d: serde_json::Map<String, Value> = ["ip", "vlan", "pic", "notes"].iter().map(|k| (k.to_string(), json!(arg[*k].as_str().unwrap_or("").trim().chars().take(if *k == "notes" { 5000 } else { 200 }).collect::<String>()))).collect();
                if d.values().all(|v| v == "") { return Some(self.vault.remove(&format!("dev:{key}")).map(|_| json!(true))); }
                let mut d = Value::Object(d);
                d["updated"] = json!(now());
                if !self.vault.data["devices"].is_object() { self.vault.data["devices"] = json!({}); }
                self.vault.data["devices"][&key] = d;
                return Some(self.vault.save().map(|_| json!(true)));
            }
            "deviceList" => {
                let mut v: Vec<Value> = self.vault.data["devices"].as_object().into_iter().flatten().map(|(h, d)| { let mut d = d.clone(); d["host"] = json!(h); d })
                    .filter(|d| s.is_empty() || d.to_string().to_lowercase().contains(&s)).collect();
                v.sort_by(|a, b| a["host"].as_str().cmp(&b["host"].as_str()));
                json!(v)
            }
            "pwImport" => {
                let Some(f) = rfd::FileDialog::new().set_title("Import passwords (CSV)").add_filter("CSV", &["csv"]).pick_file() else { return Some(Ok(Value::Null)) };
                let rows = match std::fs::read_to_string(f).map_err(|e| e.to_string()).and_then(|t| vault::parse_csv(&t)) { Ok(r) => r, Err(e) => return Some(Err(e)) };
                let (mut added, mut updated) = (0, 0);
                for r in &rows {
                    let u = r["url"].as_str().unwrap_or("");
                    let origin = Self::pw_origin(&if u.contains("://") { u.to_string() } else { format!("https://{u}") });
                    if origin.is_empty() { continue; }
                    let same = self.vault.entries().iter().find(|e| e["origin"] == origin && e["username"] == r["username"]).cloned();
                    if same.as_ref().is_some_and(|s| s["password"] == r["password"]) { continue; }
                    if same.is_some() { updated += 1 } else { added += 1 }
                    let _ = self.pw_upsert(&json!({ "origin": origin, "username": r["username"], "password": r["password"], "title": r["title"], "notes": r["notes"], "otp": r["otp"] }));
                }
                if let Err(e) = self.vault.save() { return Some(Err(e)); }
                json!({ "added": added, "updated": updated, "total": rows.len() })
            }
            "pwExport" => {
                if !self.vault.unlocked() || !self.vault.unlock(arg.as_str().unwrap_or("")) { return Some(Ok(json!(false))); }
                let Some(f) = rfd::FileDialog::new().set_title("Export passwords (CSV)").set_directory(dirs::download_dir().unwrap_or_default()).set_file_name("Almac Passwords.csv").save_file() else { return Some(Ok(Value::Null)) };
                let entries = self.vault.entries().clone();
                if let Err(e) = store::write_private(&f, vault::to_csv(&entries).as_bytes()) { return Some(Err(e.to_string())); }
                self.pw_touch();
                json!(entries.len())
            }
            _ => Value::Null,
        };
        Some(Ok(r))
    }

    // ---------- menu ----------
    fn menu(&mut self, id: &str) {
        if let Some(ch) = id.strip_prefix("send:") {
            let _ = self.ui.focus();
            if ch == "open-find" { self.cmd("findOpen", Value::Null); }
            if ch == "focus-url" && self.active().is_none() { self.new_tab(None, None, true, None); }
            self.emit(ch, Value::Null);
        } else if let Some(rest) = id.strip_prefix("cmd:") {
            let (c, a) = rest.split_once('=').unwrap_or((rest, ""));
            let arg = serde_json::from_str(a).unwrap_or(Value::Null);
            if c == "newTab" {
                self.cmd("newTab", Value::Null);
                let _ = self.ui.focus();
                self.emit("focus-url", Value::Null);
            } else {
                self.cmd(c, arg);
            }
        } else if let Some(page) = id.strip_prefix("page:") {
            self.open_page(page, false);
        }
    }

    // ---------- ad blocker ----------
    fn start_adblock(&mut self) {
        #[cfg(target_os = "macos")]
        {
            let (slot, p) = (self.rules.clone(), self.proxy.clone());
            crate::adblock::wk::lookup(move |lists| {
                if !lists.is_empty() {
                    *slot.borrow_mut() = lists;
                    let _ = p.send_event(Ev::RulesReady);
                }
            });
        }
        let (dir, p) = (self.data.clone(), self.proxy.clone());
        std::thread::spawn(move || {
            if let Some(json) = crate::adblock::rules_json(&dir) {
                let _ = p.send_event(Ev::Rules(json));
            }
            if let Some(js) = crate::adblock::scriptlets(&dir) {
                let _ = p.send_event(Ev::Scriptlets(js));
            }
        });
    }
    fn compile_rules(&mut self, json: Vec<String>) {
        #[cfg(target_os = "macos")]
        {
            let (slot, p) = (self.rules.clone(), self.proxy.clone());
            crate::adblock::wk::compile(json, move |lists| {
                if !lists.is_empty() {
                    *slot.borrow_mut() = lists;
                    let _ = p.send_event(Ev::RulesReady);
                }
            });
        }
        #[cfg(not(target_os = "macos"))]
        let _ = json;
    }
    /// Floating thumbnail at the bottom right, like macOS after ⌘⇧4: slides in, click opens the file, slides out after 5 s.
    fn show_shot(&mut self, data_url: &str, path: PathBuf, png: &[u8]) {
        let dim = |o: usize| u32::from_be_bytes([png[o], png[o + 1], png[o + 2], png[o + 3]]) as f64; // PNG IHDR width/height
        let (iw, ih) = (dim(16).max(1.0), dim(20).max(1.0));
        let (tw, pad) = (220.0, 14.0);
        let th = (tw * ih / iw).clamp(60.0, 220.0);
        let (w, h) = self.content_size();
        let html = format!(r#"<!DOCTYPE html><style>html,body{{margin:0;background:transparent;overflow:hidden}}
img{{position:absolute;inset:{pad}px;width:{tw}px;height:{th}px;object-fit:cover;object-position:top;border-radius:8px;cursor:pointer;
box-shadow:0 6px 20px rgba(0,0,0,.35),0 0 0 .5px rgba(0,0,0,.25)}}</style>
<img src="{data_url}" onclick="window.ipc.postMessage('open')">"#);
        let p = self.proxy.clone();
        let (vw, vh) = (tw + pad * 2.0, th + pad * 2.0);
        self.shot = None; // replace an earlier thumbnail
        match WebViewBuilder::new()
            .with_html(html)
            .with_transparent(true)
            .with_bounds(Rect { position: LogicalPosition::new(w, h - vh - 8.0).into(), size: LogicalSize::new(vw, vh).into() })
            .with_ipc_handler(move |_| { let _ = p.send_event(Ev::ShotOpen); })
            .build_as_child(&self.window)
        {
            Ok(v) => {
                #[cfg(target_os = "macos")]
                slide(&v, -(vw + 8.0), 0.35);
                self.shot = Some((v, path, now() + 5000.0, false));
            }
            Err(e) => eprintln!("screenshot thumbnail: {e}"),
        }
    }
    // ---------- in-app update (src/updater.rs) ----------
    fn update_check(&mut self, manual: bool) {
        if ["checking", "downloading", "ready"].iter().any(|s| self.update["status"] == *s) {
            return;
        }
        if let Some(why) = crate::updater::cannot_update() {
            if manual { self.update = json!({ "status": "error", "error": why }); self.mark(); }
            return;
        }
        self.update = json!({ "status": "checking", "error": "" });
        self.mark();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let patch = match crate::updater::check(env!("CARGO_PKG_VERSION")) {
                Ok(Some((version, notes, file))) => json!({ "status": "available", "version": version, "notes": notes, "file": file }),
                Ok(None) => json!({ "status": if manual { "latest" } else { "idle" } }),
                Err(e) => json!({ "status": if manual { "error" } else { "idle" }, "error": e }),
            };
            let _ = p.send_event(Ev::Update(patch));
        });
    }
    fn update_download(&mut self) {
        if self.update["status"] != "available" {
            return;
        }
        let (version, file) = (self.update["version"].as_str().unwrap_or("").to_string(), self.update["file"].clone());
        self.update["status"] = json!("downloading");
        self.update["progress"] = json!(0.0);
        self.mark();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let last = std::cell::Cell::new(0.0);
            let r = crate::updater::download(&version, &file, |f| {
                if f - last.get() >= 0.02 { last.set(f); let _ = p.send_event(Ev::Update(json!({ "progress": f }))); }
            });
            let _ = p.send_event(Ev::Update(match r {
                Ok((app, dir)) => json!({ "status": "ready", "progress": 1.0, "app": app, "dir": dir }),
                Err(e) => json!({ "status": "error", "error": e }),
            }));
        });
    }
    fn screenshot(&self, i: usize) {
        let t = &self.tabs[i];
        let Some(v) = &t.view else { return };
        let (p, url, title) = (self.proxy.clone(), t.url.clone(), t.title.clone());
        #[cfg(target_os = "macos")]
        {
            let block = block2::RcBlock::new(move |img: *mut objc2_app_kit::NSImage, _err: *mut objc2_foundation::NSError| {
                let png = unsafe { img.as_ref() }.and_then(png_of);
                let _ = p.send_event(Ev::Shot(png, url.clone(), title.clone()));
            });
            unsafe { v.webview().takeSnapshotWithConfiguration_completionHandler(None, &block) };
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (v, p.send_event(Ev::Shot(None, url, title)));
    }
    fn paused_sites(&self) -> Vec<String> {
        self.st["adblockPaused"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
    }
    fn blocks_on(&self, url: &str) -> bool {
        let h = host_of(url);
        self.st["adblock"] == true && !self.paused_sites().iter().any(|s| h == *s || h.ends_with(&format!(".{s}")))
    }
    /// WebKit rule lists of one tab follow the setting and the site it is on.
    fn sync_rules(&self, i: usize) {
        #[cfg(target_os = "macos")]
        if let Some(v) = &self.tabs[i].view {
            let m = v.manager();
            unsafe { m.removeAllContentRuleLists() };
            if self.blocks_on(&self.tabs[i].url) {
                for r in self.rules.borrow().iter() {
                    unsafe { m.addContentRuleList(r) };
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = i;
    }
    /// Init scripts (scriptlets) are fixed when a page is created: recreate awake tabs on matching hosts, shown ones reload.
    fn rebuild_views(&mut self, on_host: impl Fn(&str) -> bool) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].view.is_some() && on_host(&host_of(&self.tabs[i].url)) {
                self.sleep(i);
            }
        }
        self.layout_and_render();
    }
    fn apply_rules(&mut self) {
        #[cfg(target_os = "macos")]
        {
            for i in 0..self.tabs.len() {
                self.sync_rules(i);
            }
        }
        self.mark();
    }
}

trait SortTs {
    fn tap_sort_ts(self) -> Self;
}
impl SortTs for Vec<Hist> {
    fn tap_sort_ts(mut self) -> Self {
        self.sort_by(|a, b| b.ts.total_cmp(&a.ts));
        self
    }
}

fn pw_script() -> String {
    // password-preload.js from the Electron version, with ipcRenderer mapped onto wry IPC
    format!(r#"(() => {{
  const pending = new Map(), listeners = {{}}; let seq = 0
  Object.defineProperty(window, '__almacPwReply', {{ value: (id, v) => {{ const r = pending.get(id); pending.delete(id); r && r(v) }} }})
  Object.defineProperty(window, '__almacPwEvent', {{ value: (ch, arg) => (listeners[ch] || []).forEach(f => f(null, arg)) }})
  const ipcRenderer = {{
    invoke: (_, type, arg) => new Promise(r => {{ const id = ++seq; pending.set(id, r); window.ipc.postMessage(JSON.stringify({{ k: 'pw', id, type, arg }})) }}),
    on: (ch, fn) => {{ (listeners[ch] ||= []).push(fn) }},
  }}
  const require = () => ({{ ipcRenderer }})
  {{ // own block: the preload declares its own `const {{ ipcRenderer }}`, a redeclaration (SyntaxError) in the same scope
  {PW_PRELOAD}
  }}
}})()"#)
}

/// Where macOS saves screenshots (Screenshot app → Options → Save to), else the Desktop.
fn screenshot_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let set = std::process::Command::new("defaults").args(["read", "com.apple.screencapture", "location"]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
    let dir = match set {
        Some(s) if s.starts_with("~/") => home.join(&s[2..]),
        Some(s) => PathBuf::from(s),
        None => home.join("Desktop"),
    };
    if dir.is_dir() { dir } else { home.join("Desktop") }
}

fn unique_path(dir: &std::path::Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (base, ext) = match name.rsplit_once('.') { Some((b, e)) if !b.is_empty() => (b.to_string(), format!(".{e}")), _ => (name.to_string(), String::new()) };
    (1..).map(|i| dir.join(format!("{base} ({i}){ext}"))).find(|p| !p.exists()).unwrap()
}

fn launch(url: &str) {
    let _ = std::process::Command::new("open").arg(url).spawn();
}

fn copy(text: &str) {
    if let Ok(mut c) = arboard::Clipboard::new() {
        let _ = c.set_text(text.to_string());
    }
}

fn remove_stores(keys: Vec<String>) {
    #[cfg(target_os = "macos")]
    for k in keys {
        WebView::remove_data_store(&data_store_id(&k), |_| {});
    }
    #[cfg(not(target_os = "macos"))]
    let _ = keys;
}

#[cfg(target_os = "macos")]
fn png_of(img: &objc2_app_kit::NSImage) -> Option<Vec<u8>> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    let tiff = img.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new()) }?;
    Some(png.to_vec())
}

#[cfg(target_os = "macos")]
fn copy_png(png: &[u8]) -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG};
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    unsafe { pb.setData_forType(Some(&objc2_foundation::NSData::with_bytes(png)), NSPasteboardTypePNG) }
}
#[cfg(not(target_os = "macos"))]
fn copy_png(_: &[u8]) -> bool { false }

/// Moves a child view sideways with Core Animation (CSS animations stall in a brand-new WKWebView).
#[cfg(target_os = "macos")]
fn slide(v: &WebView, dx: f64, secs: f64) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    let view = v.webview();
    unsafe {
        let fr: objc2_foundation::NSRect = msg_send![&*view, frame];
        let ctx = class!(NSAnimationContext);
        let _: () = msg_send![ctx, beginGrouping];
        let cur: *mut AnyObject = msg_send![ctx, currentContext];
        let _: () = msg_send![cur, setDuration: secs];
        let anim: *mut AnyObject = msg_send![&*view, animator];
        let _: () = msg_send![anim, setFrameOrigin: objc2_foundation::NSPoint::new(fr.origin.x + dx, fr.origin.y)];
        let _: () = msg_send![ctx, endGrouping];
    }
}

#[cfg(target_os = "macos")]
fn round_corners(v: &WebView) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let view = v.webview();
    unsafe {
        let _: () = msg_send![&*view, setWantsLayer: true];
        let layer: *mut AnyObject = msg_send![&*view, layer];
        if let Some(layer) = layer.as_ref() {
            let _: () = msg_send![layer, setCornerRadius: 10.0f64];
            let _: () = msg_send![layer, setMasksToBounds: true];
        }
    }
}

fn whats_new() -> Value {
    let md = Assets::get("RELEASE_NOTES.md").map(|f| String::from_utf8_lossy(&f.data).to_string()).unwrap_or_default();
    let md = md.split("\n## Install").next().unwrap_or("").split("\n## Update").next().unwrap_or("").lines().filter(|l| !l.contains("Generated with [Claude Code]")).collect::<Vec<_>>().join("\n");
    json!({ "version": env!("CARGO_PKG_VERSION"), "notes": md.trim() })
}

// quick tools in ⌘K (hash / dns / whois / ip); runs on a worker thread
fn tool(kind: &str, input: &str) -> Result<Value, String> {
    use sha2::Digest;
    let host = || url::Url::parse(&if input.contains("://") { input.to_string() } else { format!("http://{input}") }).ok().and_then(|u| u.host_str().map(|h| h.trim_matches(['[', ']']).to_string())).unwrap_or(input.to_string());
    match kind {
        "hash" => Ok(json!({ "sha256": format!("{:x}", sha2::Sha256::digest(input)), "sha512": format!("{:x}", sha2::Sha512::digest(input)) })),
        "dns" => {
            use std::net::ToSocketAddrs;
            let h = host();
            if h.is_empty() { return Err("Type a host name or IP".into()); }
            let mut ips: Vec<String> = (h.as_str(), 0).to_socket_addrs().map_err(|e| e.to_string())?.map(|a| a.ip().to_string()).collect();
            ips.dedup();
            Ok(json!(format!("{h} · system resolver\n\n{}", ips.iter().map(|ip| format!("{}{ip}", if ip.contains(':') { "AAAA  " } else { "A     " })).collect::<Vec<_>>().join("\n"))))
        }
        "whois" => {
            let mut q = host();
            if q.is_empty() { return Err("Type a domain or IP".into()); }
            if q.parse::<std::net::IpAddr>().is_err() { q = psl::domain_str(&q).unwrap_or(&q).to_string(); }
            let mut hops = vec!["whois.iana.org".to_string()];
            let mut text = whois_query(&hops[0], &q)?;
            for _ in 0..2 {
                let next = text.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    ["refer", "whois", "Registrar WHOIS Server", "ReferralServer"].iter().any(|x| k.trim().eq_ignore_ascii_case(x)).then(|| v.trim().trim_start_matches("whois://").to_lowercase())
                }).filter(|n| n.contains('.') && !hops.contains(n));
                let Some(next) = next else { break };
                match whois_query(&next, &q) { Ok(t) if !t.trim().is_empty() => { hops.push(next); text = t; } _ => break }
            }
            Ok(json!(format!("{q} · {}\n\n{}", hops.join(" → "), text.trim())))
        }
        "ip" => {
            let t = ureq::get("https://www.cloudflare.com/cdn-cgi/trace").call().and_then(|mut r| r.body_mut().read_to_string()).map_err(|e| e.to_string())?;
            let kv: HashMap<&str, &str> = t.lines().filter_map(|l| l.split_once('=')).collect();
            Ok(json!([("IP", "ip"), ("Country", "loc"), ("Cloudflare PoP", "colo"), ("HTTP", "http"), ("TLS", "tls")].iter()
                .filter_map(|(label, k)| kv.get(k).map(|v| format!("{label:<16}{v}"))).collect::<Vec<_>>().join("\n")))
        }
        _ => Ok(Value::Null),
    }
}

fn whois_query(server: &str, q: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let addr = std::net::ToSocketAddrs::to_socket_addrs(&(server, 43)).map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let mut s = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(8)).map_err(|_| format!("WHOIS server {server} did not answer"))?;
    s.set_read_timeout(Some(std::time::Duration::from_secs(8))).ok();
    s.write_all(format!("{q}\r\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut out = vec![];
    let _ = s.take(300_000).read_to_end(&mut out);
    Ok(String::from_utf8_lossy(&out).to_string())
}

// ---------- app menu (same shortcuts as the Electron version) ----------
const MENU: &[(&str, &[(&str, &str, &str)])] = &[
    ("File", &[
        ("New Tab", "CmdOrCtrl+T", "cmd:newTab"), ("New Incognito Tab", "CmdOrCtrl+Shift+N", "cmd:openPrivate"),
        ("New Disposable Tab", "CmdOrCtrl+Alt+N", "cmd:openDisposable"), ("Reopen Closed Tab", "CmdOrCtrl+Shift+T", "cmd:reopenTab"),
        ("Open Location…", "CmdOrCtrl+L", "send:focus-url"), ("-", "", ""), ("Close Tab", "CmdOrCtrl+W", "cmd:closeActive"),
        ("Save Page As…", "CmdOrCtrl+S", "cmd:savePage"), ("Print…", "CmdOrCtrl+P", "cmd:print"), ("-", "", ""),
        ("Back Up Almac…", "", "cmd:backup"),
    ]),
    ("View", &[
        ("Toggle Sidebar", "CmdOrCtrl+Shift+S", "cmd:sidebarToggle"), ("Toggle Bookmark Bar", "CmdOrCtrl+Shift+B", "cmd:bookmarkBarToggle"),
        ("Reload", "CmdOrCtrl+R", "cmd:reload"), ("Hard Reload", "CmdOrCtrl+Shift+R", "cmd:hardReload"), ("-", "", ""),
        ("Actual Size", "CmdOrCtrl+0", "cmd:zoom=0"), ("Zoom In", "CmdOrCtrl+=", "cmd:zoom=1"), ("Zoom Out", "CmdOrCtrl+-", "cmd:zoom=-1"), ("-", "", ""),
        ("Reader Mode", "CmdOrCtrl+Alt+R", "cmd:reader"), ("Screenshot Page", "CmdOrCtrl+Shift+2", "cmd:screenshot"), ("Boost This Site…", "CmdOrCtrl+Alt+K", "send:open-boost"),
        ("Picture in Picture", "CmdOrCtrl+Alt+P", "cmd:pip"), ("Translate Page", "", "cmd:translate"), ("-", "", ""),
        ("View Source", "CmdOrCtrl+Alt+U", "cmd:viewSource"), ("Developer Tools", "CmdOrCtrl+Alt+I", "cmd:devtools"),
    ]),
    ("History", &[
        ("Back", "CmdOrCtrl+[", "cmd:back"), ("Forward", "CmdOrCtrl+]", "cmd:forward"), ("Show All History", "CmdOrCtrl+Y", "page:history"),
        ("Downloads", "CmdOrCtrl+J", "page:downloads"), ("Clear Browsing Data…", "CmdOrCtrl+Shift+Backspace", "page:settings/privacy"),
    ]),
    ("Bookmarks", &[("Bookmark This Page…", "CmdOrCtrl+D", "send:bookmark-current"), ("Bookmark Manager", "CmdOrCtrl+Alt+B", "page:bookmarks")]),
    ("Tab", &[
        ("Next Tab", "CmdOrCtrl+Alt+Right", "cmd:tabStep=1"), ("Previous Tab", "CmdOrCtrl+Alt+Left", "cmd:tabStep=-1"),
        ("Next Tab ", "Ctrl+Tab", "cmd:tabStep=1"), ("Previous Tab ", "Ctrl+Shift+Tab", "cmd:tabStep=-1"),
        ("Tab 1", "CmdOrCtrl+1", "cmd:tabIndex=1"), ("Tab 2", "CmdOrCtrl+2", "cmd:tabIndex=2"), ("Tab 3", "CmdOrCtrl+3", "cmd:tabIndex=3"),
        ("Tab 4", "CmdOrCtrl+4", "cmd:tabIndex=4"), ("Tab 5", "CmdOrCtrl+5", "cmd:tabIndex=5"), ("Tab 6", "CmdOrCtrl+6", "cmd:tabIndex=6"),
        ("Tab 7", "CmdOrCtrl+7", "cmd:tabIndex=7"), ("Tab 8", "CmdOrCtrl+8", "cmd:tabIndex=8"), ("Last Tab", "CmdOrCtrl+9", "cmd:tabIndex=9"),
        ("Pin / Unpin Tab", "CmdOrCtrl+Shift+D", "cmd:pinTab"), ("Mute Tab", "", "cmd:muteTab"),
    ]),
    ("Tools", &[
        ("Command Palette", "CmdOrCtrl+K", "send:open-palette"), ("Search Tabs", "CmdOrCtrl+Shift+A", "send:open-palette"),
        ("Find…", "CmdOrCtrl+F", "send:open-find"), ("Find Next", "CmdOrCtrl+G", "send:find-next"), ("Find Previous", "CmdOrCtrl+Shift+G", "send:find-prev"),
        ("Almac Passwords", "CmdOrCtrl+Shift+P", "send:open-passwords"), ("Fill Password", "CmdOrCtrl+Shift+L", "cmd:pwFillActive"),
        ("Settings…", "CmdOrCtrl+,", "page:settings"), ("Keyboard Shortcuts", "CmdOrCtrl+/", "send:open-shortcuts"), ("What's New…", "", "cmd:whatsNew"),
    ]),
];

fn build_menu() -> muda::Menu {
    use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
    let menu = Menu::new();
    let app = Submenu::with_items("Almac Browruster", true, &[
        &PredefinedMenuItem::about(None, None), &MenuItem::with_id("cmd:updateCheckOpen", "Check for Updates…", true, None), &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(None), &PredefinedMenuItem::hide_others(None), &PredefinedMenuItem::show_all(None),
        &PredefinedMenuItem::separator(), &PredefinedMenuItem::quit(None),
    ]).unwrap();
    // Edit menu is what makes ⌘C / ⌘V / ⌘A work inside WKWebView
    let edit = Submenu::with_items("Edit", true, &[
        &PredefinedMenuItem::undo(None), &PredefinedMenuItem::redo(None), &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::cut(None), &PredefinedMenuItem::copy(None), &PredefinedMenuItem::paste(None), &PredefinedMenuItem::select_all(None),
    ]).unwrap();
    menu.append_items(&[&app, &edit]).unwrap();
    for (title, items) in MENU {
        let sub = Submenu::new(*title, true);
        for (label, accel, id) in *items {
            if *label == "-" {
                sub.append(&PredefinedMenuItem::separator()).unwrap();
                continue;
            }
            let acc = (!accel.is_empty()).then(|| accel.parse::<muda::accelerator::Accelerator>().ok()).flatten();
            sub.append(&MenuItem::with_id(*id, *label, true, acc)).unwrap();
        }
        menu.append(&sub).unwrap();
    }
    let window = Submenu::with_items("Window", true, &[&PredefinedMenuItem::minimize(None), &PredefinedMenuItem::fullscreen(None)]).unwrap();
    menu.append(&window).unwrap();
    menu
}

fn shortcuts() -> Value {
    let sym = |a: &str| a.split('+').map(|k| match k { "CmdOrCtrl" => "⌘", "Ctrl" => "⌃", "Alt" => "⌥", "Shift" => "⇧", "Right" => "→", "Left" => "←", "Backspace" => "⌫", "Tab" => "Tab", k => k }).collect::<String>().to_uppercase();
    let mut sections: Vec<Value> = MENU.iter().map(|(title, items)| {
        let rows: Vec<Value> = items.iter().filter(|(l, a, _)| *l != "-" && !a.is_empty() && !l.starts_with("Tab ") && *l != "Last Tab").map(|(l, a, _)| json!({ "label": l.trim(), "keys": [sym(a)] })).collect();
        json!({ "title": title, "items": rows })
    }).collect();
    sections.push(json!({ "title": "Tabs", "items": [{ "label": "Go to tab 1–8 / last tab", "keys": ["⌘1–⌘8", "⌘9"] }] }));
    json!(sections)
}

#[cfg(test)]
mod tests {
    // the password script once shipped as a SyntaxError (const declared twice) and silently never ran
    #[test]
    fn password_script_parses() {
        let dir = std::env::temp_dir().join(format!("almac-pw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("pw.js");
        std::fs::write(&f, super::pw_script()).unwrap();
        match std::process::Command::new("node").arg("--check").arg(&f).output() {
            Ok(o) => assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)),
            Err(_) => eprintln!("node not installed: password script not checked"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(site_of("https://49.128.186.178:8443"), "49.128.186.178");
        assert!(!is_web_scheme("msteams:/l/meetup-join/19%3ameeting") && !is_web_scheme("zoommtg://zoom.us/join?confno=1"));
        assert!(is_web_scheme("https://teams.microsoft.com/") && is_web_scheme("about:blank") && is_web_scheme("blob:https://x/1"));
        assert_eq!(title_count("(3) Inbox - Gmail"), 3);
        assert_eq!(title_count("Inbox (12) - me@x.com - Gmail"), 12);
        assert_eq!(title_count("Hello"), 0);
        assert_eq!(strip_tracking("https://a.com/p?utm_source=x&id=1&fbclid=y").as_deref(), Some("https://a.com/p?id=1"));
        assert_eq!(strip_tracking("https://a.com/p?utm_source=x").as_deref(), Some("https://a.com/p"));
        assert!(strip_tracking("https://a.com/p?id=1").is_none());
        assert_eq!(day_key(0.0), "1970-01-01");
        assert_eq!(day_key(1_766_016_000_000.0), "2025-12-18");
        assert_eq!(App::pw_origin("https://www.github.com/login?x=1"), "https://github.com");
        assert_eq!(App::pw_origin("http://localhost:3000/"), "http://localhost:3000");
        for (_, items) in MENU {
            for (l, a, _) in *items {
                assert!(a.is_empty() || a.parse::<muda::accelerator::Accelerator>().is_ok(), "bad accelerator {a} for {l}");
            }
        }
    }
}
