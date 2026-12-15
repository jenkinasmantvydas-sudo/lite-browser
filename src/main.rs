// On Windows, release builds run as a normal window app (no black console
// window behind it). Debug builds keep the console so you can see error messages.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

//! Lite Browser: a small, lightweight browser written in Rust.
//!
//! How it works (the big picture):
//!
//!   * `tao` creates the native window and runs the event loop.
//!   * `wry` gives us "webviews": the operating system's own web engine
//!     (WebView2 on Windows, WebKit on macOS and Linux) that renders pages.
//!   * The window holds ONE small webview for the toolbar (tabs, address bar,
//!     buttons: written in plain HTML/JS in `ui.html`) and ONE webview per tab.
//!   * The toolbar talks to Rust by sending JSON messages ("IPC"), and Rust
//!     talks back by running JavaScript in the toolbar.
//!   * The browser's own pages (lite://history, lite://bookmarks, ...) are
//!     generated in `pages.rs` and served through a custom `lite://` address.
//!   * To save RAM, tabs you haven't looked at for a while are SUSPENDED:
//!     their webview is destroyed (freeing its memory) and recreated from the
//!     saved URL when you come back to them.
//!
//! Files:
//!   main.rs      the window, tabs and all the wiring (this file)
//!   store.rs     bookmarks, history, downloads, saved tab sets, settings
//!   pages.rs     the lite:// pages
//!   urls.rs      address helpers
//!   blocker.rs   ad and tracker blocking
//!
//! Reading tips for Rust beginners:
//!   * `enum` = "one of several possibilities". `match` = "handle each one".
//!   * `Option<T>` = "maybe a T": either `Some(value)` or `None`.
//!   * `let _ = something();` = "I know this can fail, and I don't care".
//!   * `&self` = a method that reads the struct, `&mut self` = one that changes it.

mod b64;
mod blocker;
mod pages;
mod store;
mod urls;

use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use blocker::Blocker;
use serde::{Deserialize, Serialize};
use store::{data_dir, SavedTab, Store};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Icon, Window, WindowBuilder},
};
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    http::{header::CONTENT_TYPE, Request, Response},
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};

// ---------------------------------------------------------------------------
// Settings you can tweak
// ---------------------------------------------------------------------------

/// Height of the toolbar (tab strip + address bar) in logical pixels.
/// Must match the two rows in `ui.html` (40px + 44px).
const TOOLBAR_HEIGHT: u32 = 84;

/// Extra toolbar row (the find bar) that slides in below the address bar.
const EXTRA_ROW_HEIGHT: u32 = 40;

/// Width of the left sidebar (bookmarks, history, zoom ...) in logical pixels.
const SIDEBAR_WIDTH: u32 = 232;

/// The zoom levels the + and - buttons step through (1.0 = 100%).
const ZOOM_STEPS: [f64; 13] = [0.3, 0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

/// A background tab is suspended after this many seconds without being viewed.
/// Override with the environment variable LITE_SUSPEND_SECS (handy for testing).
const DEFAULT_SUSPEND_SECS: u64 = 300;

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Everything that can wake up the main event loop from "outside".
#[derive(Debug)]
enum UserEvent {
    /// A message from the toolbar (the user clicked something).
    Toolbar(ToolbarMsg),
    /// A message from a web page (only a tiny, safe set: see `TabMsg`).
    Tab(u32, TabMsg),
    /// A message from one of OUR OWN pages (lite://history ...), which is allowed to do more.
    Internal(u32, InternalMsg),
    /// The main page of a tab started or finished loading. (Iframes don't
    /// trigger this, so the address bar never shows an ad iframe's address.)
    PageLoad { id: u32, started: bool, url: String },
    /// A page's title changed.
    TitleChanged(u32, String),
    /// A page asked to open a link in a new window (target="_blank").
    OpenInNewTab(String, bool),
    /// A download finished (or failed).
    DownloadDone {
        url: String,
        path: Option<PathBuf>,
        ok: bool,
    },
    /// Periodic timer used for suspending idle tabs and saving things.
    Tick,
}

/// Messages the TOOLBAR may send. `serde` turns the JSON text from JavaScript
/// into one of these variants, for example {"cmd":"close_tab","id":3}.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum ToolbarMsg {
    Ready,
    NewTab,
    CloseTab { id: u32 },
    CloseTabActive,
    SwitchTab { id: u32 },
    NextTab,
    PrevTab,
    Navigate { input: String },
    Back,
    Forward,
    Reload,
    Home,
    ToggleBlocker,
    ToggleBookmark,
    Open { page: String },
    ToggleSidebar,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ReopenTab,
    Reader,
    NewPrivateTab,
    /// The tab right-click menu opened or closed (it covers the page while open).
    Overlay { open: bool },
    TabAction { id: u32, action: String },
    MoveTab { id: u32, before: Option<u32> },
    /// Switch the blocker off/on for the site you are on.
    ToggleSiteShield,
    /// The address bar text changed: look for suggestions.
    Suggest { text: String },
    SuggestClose,
    FindOpen,
    FindClose,
    /// Typed in the find box: search from the start of the match.
    FindText { text: String },
    /// Enter / Shift+Enter in the find box: next or previous match.
    Find { text: String, forward: bool },
}

/// Messages a WEB PAGE may send. Web pages are untrusted, so this list is
/// deliberately tiny: they can report their address, keyboard shortcuts, and
/// counts. Anything else fails to parse and is ignored.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum TabMsg {
    Url { url: String },
    Shortcut { action: Shortcut },
    /// "I stopped `n` requests to ad/tracker domains" (from blocker.js).
    Blocked { n: u32 },
    /// "The find box's text appears `n` times on this page."
    FindCount { n: u32 },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shortcut {
    NewTab,
    CloseTab,
    FocusAddress,
    NextTab,
    PrevTab,
    Reload,
    Back,
    Forward,
    Bookmark,
    Find,
    History,
    Downloads,
    Bookmarks,
    Sidebar,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ReopenTab,
    PrivateTab,
}

/// One bookmark read from a browser's exported bookmarks file.
#[derive(Debug, Deserialize)]
struct ImportedBookmark {
    title: String,
    url: String,
}

/// Messages our OWN pages may send. These are only accepted from addresses
/// that come from the `lite://` handler (see `urls::trusted_page`); a normal
/// web page that sends them is ignored.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum InternalMsg {
    BookmarkRemove { id: u64 },
    HistoryRemove { id: u64 },
    HistoryClear,
    DownloadShow { id: u64 },
    DownloadRemove { id: u64 },
    DownloadsClear,
    SetSave { name: String },
    SetOpen { id: u64, replace: bool },
    SetDelete { id: u64 },
    SetEngine { key: String },
    SetCustomSearch { url: String },
    ToggleBlocker,
    SetTheme { value: String },
    SetAccent { value: String },
    SetPrivacy { key: String, on: bool },
    SetStartup { mode: String, url: String },
    SleepTab { id: u32 },
    SleepOthers,
    GotoTab { id: u32 },
    ExportBackup,
    ImportBackup { text: String },
    ImportBookmarks { items: Vec<ImportedBookmark> },
    /// Open the Windows page where you choose your default browser.
    OpenDefaultApps,
    /// A photo for the new-tab page, as a data:image/jpeg URL made by the page.
    SetBackground { data: String },
    ClearBackground,
    /// Search box on the new-tab page.
    NewtabGo { input: String },
    ShieldRemove { host: String },
    ClearSiteData,
}

/// JavaScript injected into the top frame of every page. It reports address
/// changes of single-page apps and forwards keyboard shortcuts, because once a
/// web page has keyboard focus, the toolbar can't see your key presses.
const TAB_INIT_SCRIPT: &str = r#"
(() => {
  const send = (m) => { try { window.ipc.postMessage(JSON.stringify(m)); } catch (_) {} };
  const reportUrl = () => send({ cmd: 'url', url: location.href });

  for (const fn of ['pushState', 'replaceState']) {
    const original = history[fn];
    history[fn] = function () { const r = original.apply(this, arguments); reportUrl(); return r; };
  }
  addEventListener('popstate', reportUrl);
  addEventListener('hashchange', reportUrl);

  addEventListener('keydown', (e) => {
    const mod = e.ctrlKey || e.metaKey;
    const key = (e.key || '').toLowerCase();
    let action = null;
    if (mod && !e.shiftKey && key === 't') action = 'new_tab';
    else if (mod && key === 'w') action = 'close_tab';
    else if (mod && key === 'l') action = 'focus_address';
    else if ((mod && key === 'r') || e.key === 'F5') action = 'reload';
    else if (mod && !e.shiftKey && key === 'd') action = 'bookmark';
    else if (mod && !e.shiftKey && key === 'f') action = 'find';
    else if (mod && !e.shiftKey && key === 'h') action = 'history';
    else if (mod && !e.shiftKey && key === 'j') action = 'downloads';
    else if (mod && e.shiftKey && key === 'o') action = 'bookmarks';
    else if (mod && !e.shiftKey && key === 'b') action = 'sidebar';
    else if (mod && e.shiftKey && key === 't') action = 'reopen_tab';
    else if (mod && e.shiftKey && key === 'n') action = 'private_tab';
    else if (mod && (e.key === '+' || e.key === '=')) action = 'zoom_in';
    else if (mod && (e.key === '-' || e.key === '_')) action = 'zoom_out';
    else if (mod && e.key === '0') action = 'zoom_reset';
    else if (e.altKey && e.key === 'ArrowLeft') action = 'back';
    else if (e.altKey && e.key === 'ArrowRight') action = 'forward';
    else if (e.ctrlKey && e.key === 'Tab') action = e.shiftKey ? 'prev_tab' : 'next_tab';
    if (action) { e.preventDefault(); send({ cmd: 'shortcut', action }); }
  }, true);

  // Ctrl + mouse wheel zooms, like in other browsers.
  addEventListener('wheel', (e) => {
    if (!(e.ctrlKey || e.metaKey)) return;
    e.preventDefault();
    send({ cmd: 'shortcut', action: e.deltaY < 0 ? 'zoom_in' : 'zoom_out' });
  }, { capture: true, passive: false });
})();
"#;

/// Cleans links just before you click them: removes tracking parameters and
/// opens http:// links as https://. The two switches are filled in by Rust.
/// (The parameter names match `TRACKING_PARAMS` in urls.rs.)
const PRIVATE_HTML: &str = r#"<!doctype html><meta charset="utf-8"><title>Private tab</title>
<style>html,body{height:100%;margin:0}body{background:#17141f;color:#e8e4f2;font:15px system-ui,sans-serif;display:flex;align-items:center;justify-content:center;text-align:center}
div{max-width:460px;padding:24px}h1{font-size:26px;margin:0 0 10px}p{color:#aaa3c0;line-height:1.5;margin:6px 0}b{color:#b79cff}</style>
<div><h1>&#128374; <b>Private tab</b></h1><p>Type a website or a search in the address bar above.</p>
<p>This tab's history, cookies and logins are thrown away when you close it, and it is not saved in your session.</p></div>"#;

const LINK_SCRIPT: &str = r#"
(() => {
  const STRIP = __STRIP__, UPGRADE = __UPGRADE__;
  const names = new Set(['fbclid','gclid','dclid','gbraid','wbraid','msclkid','yclid','igshid','mc_eid','mc_cid','_ga','_gl','twclid','ttclid','li_fat_id','vero_id']);
  const local = (h) => h === 'localhost' || h.endsWith('.localhost') || h.endsWith('.local') || !h.includes('.')
    || /^(10|127)\./.test(h) || /^192\.168\./.test(h) || /^172\.(1[6-9]|2\d|3[01])\./.test(h);
  const clean = (a) => {
    try {
      if (!a || !a.href || !/^https?:$/.test(a.protocol)) return;
      const u = new URL(a.href);
      let changed = false;
      if (STRIP) {
        for (const k of [...u.searchParams.keys()]) {
          if (k.toLowerCase().startsWith('utm_') || names.has(k.toLowerCase())) { u.searchParams.delete(k); changed = true; }
        }
      }
      if (UPGRADE && u.protocol === 'http:' && !u.port && !local(u.hostname)) { u.protocol = 'https:'; changed = true; }
      if (changed) a.href = u.href;
    } catch (_) {}
  };
  const find = (e) => e.target && e.target.closest ? e.target.closest('a[href]') : null;
  for (const type of ['mousedown', 'click', 'auxclick', 'keydown']) {
    addEventListener(type, (e) => clean(find(e)), true);
  }
})();
"#;


/// Reader mode: a clean, readable copy of the article drawn over the page.
/// Press the button again (or Esc) to close it. Everything is built with
/// textContent, so nothing from the page is ever run or inserted as HTML.
const READER_SCRIPT: &str = r#"
(() => {
  const ID = '__lite_reader__';
  const old = document.getElementById(ID);
  if (old) { old.remove(); document.documentElement.style.overflow = ''; return; }
  const theme = '__THEME__';
  const dark = theme === 'light' ? false : theme === 'system' ? matchMedia('(prefers-color-scheme: dark)').matches : true;
  const C = dark
    ? { bg: '#1b1c20', fg: '#e8eaed', mut: '#9aa0a6', bar: '#25272c', acc: '__AD__' }
    : { bg: '#fbfbfa', fg: '#1f2328', mut: '#5f6670', bar: '#eceef2', acc: '__AL__' };

  const skip = 'nav,aside,footer,header,form,script,style,noscript,[role=navigation],[role=banner],[aria-hidden=true],.comments,#comments,.sidebar,.advert,.ad,.share';
  const textLen = (el) => [...el.querySelectorAll('p')].reduce((n, p) => n + p.textContent.trim().length, 0);
  let root = document.body, best = 300;
  for (const el of document.querySelectorAll('article, main, [role=main], .post, .article, .entry-content, #content')) {
    const n = textLen(el);
    if (n > best) { best = n; root = el; }
  }
  // Pages without a clear <article>: the best container is the one that
  // holds the most long paragraphs (link lists and menus have none).
  if (root === document.body) {
    const score = new Map();
    for (const p of document.querySelectorAll('p')) {
      if (p.closest(skip)) continue;
      const len = p.textContent.trim().length;
      if (len < 80) continue;
      let up = p.parentElement;
      for (let i = 0; i < 3 && up && up !== document.body; i++, up = up.parentElement) {
        score.set(up, (score.get(up) || 0) + len / (i + 1));
      }
    }
    let top = 0;
    for (const [el, n] of score) if (n > top) { top = n; root = el; }
  }

  const blocks = [];
  let chars = 0;
  for (const el of root.querySelectorAll('h1,h2,h3,h4,p,blockquote,pre,ul,ol,img')) {
    if (el.closest(skip)) continue;
    if (/^H[1-4]$/.test(el.tagName) && el.closest('a,li')) continue;
    if (el.tagName === 'UL' || el.tagName === 'OL') {
      const links = [...el.querySelectorAll('a')].reduce((n, a) => n + a.textContent.length, 0);
      if (links > el.textContent.length * 0.6) continue;
    }
    if (el.tagName !== 'UL' && el.tagName !== 'OL' && el.parentElement && el.parentElement.closest('blockquote,li') && el.tagName !== 'IMG' && el.tagName !== 'BLOCKQUOTE') continue;
    if (el.tagName === 'IMG') {
      const src = el.currentSrc || el.src || '';
      if (/^https?:/i.test(src) && el.naturalWidth >= 300) blocks.push({ t: 'img', src, alt: el.alt || '' });
      continue;
    }
    const text = el.textContent.replace(/\s+/g, ' ').trim();
    if (!text || (el.tagName === 'P' && text.length < 25) || text === (document.title || '').trim()) continue;
    chars += text.length;
    if (el.tagName === 'UL' || el.tagName === 'OL') {
      blocks.push({ t: el.tagName.toLowerCase(), items: [...el.children].map((li) => li.textContent.replace(/\s+/g, ' ').trim()).filter(Boolean).slice(0, 60) });
    } else blocks.push({ t: el.tagName.toLowerCase(), text });
  }

  const box = document.createElement('div');
  box.id = ID;
  box.style.cssText = `position:fixed;inset:0;z-index:2147483647;overflow:auto;background:${C.bg};color:${C.fg};font:19px/1.7 Georgia,'Times New Roman',serif;`;
  const bar = document.createElement('div');
  bar.style.cssText = `position:sticky;top:0;display:flex;gap:8px;align-items:center;padding:10px 16px;background:${C.bar};font:14px system-ui,sans-serif;`;
  const label = document.createElement('span');
  label.textContent = 'Reader mode';
  label.style.cssText = `flex:1;color:${C.mut};`;
  const mk = (txt, fn) => { const b = document.createElement('button'); b.textContent = txt; b.style.cssText = `border:0;border-radius:8px;padding:6px 12px;cursor:pointer;background:transparent;color:${C.fg};font:inherit;`; b.onclick = fn; return b; };
  let size = 19;
  const body = document.createElement('div');
  body.style.cssText = 'max-width:720px;margin:0 auto;padding:24px 20px 80px;';
  const close = () => { box.remove(); document.documentElement.style.overflow = ''; removeEventListener('keydown', onKey, true); };
  const onKey = (e) => { if (e.key === 'Escape') close(); };
  addEventListener('keydown', onKey, true);
  bar.append(label, mk('A−', () => { size = Math.max(14, size - 2); box.style.fontSize = size + 'px'; }), mk('A+', () => { size = Math.min(32, size + 2); box.style.fontSize = size + 'px'; }), mk('✕ Close', close));

  const h = document.createElement('h1');
  h.textContent = document.title || 'Untitled';
  h.style.cssText = 'font-size:1.7em;line-height:1.25;margin:0 0 .8em;';
  body.append(h);
  if (chars < 200) {
    const p = document.createElement('p');
    p.textContent = "Reader mode couldn't find an article on this page.";
    p.style.color = C.mut;
    body.append(p);
  }
  for (const b of blocks) {
    let n;
    if (b.t === 'img') { n = document.createElement('img'); n.src = b.src; n.alt = b.alt; n.style.cssText = 'max-width:100%;height:auto;border-radius:8px;margin:.6em 0;'; }
    else if (b.t === 'ul' || b.t === 'ol') { n = document.createElement(b.t); for (const it of b.items) { const li = document.createElement('li'); li.textContent = it; n.append(li); } }
    else { n = document.createElement(b.t === 'pre' ? 'pre' : b.t === 'blockquote' ? 'blockquote' : b.t === 'p' ? 'p' : 'h2'); n.textContent = b.text;
      if (b.t === 'blockquote') n.style.cssText = `border-left:3px solid ${C.acc};margin:1em 0;padding-left:1em;color:${C.mut};`;
      if (b.t === 'pre') n.style.cssText = 'white-space:pre-wrap;font:14px/1.5 ui-monospace,monospace;overflow:auto;';
      if (b.t.startsWith('h')) n.style.cssText = 'font-size:1.25em;margin:1.4em 0 .4em;line-height:1.3;'; }
    body.append(n);
  }
  box.append(bar, body);
  document.documentElement.append(box);
  document.documentElement.style.overflow = 'hidden';
})();
"#;

/// Find-in-page. `__TEXT__` is replaced with the search text as a JS string.
/// Selects the first match, then counts all matches and reports the count.
const FIND_TEXT_SCRIPT: &str = r#"
(() => {
  const t = __TEXT__;
  const s = getSelection();
  if (s && s.rangeCount) s.collapseToStart();
  if (t) window.find(t, false, false, true, false, true, false);
  let n = 0;
  if (t) {
    const q = t.toLowerCase();
    const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode()) && n < 9999) {
      const v = node.nodeValue.toLowerCase();
      let i = -1;
      while ((i = v.indexOf(q, i + 1)) !== -1 && n < 9999) n++;
    }
  }
  try { window.ipc.postMessage(JSON.stringify({ cmd: 'find_count', n })); } catch (_) {}
})();
"#;

const FIND_STEP_SCRIPT: &str = "window.find(__TEXT__, false, __BACK__, true, false, true, false);";

// ---------------------------------------------------------------------------
// Saved session (so your tabs come back next time)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Default)]
struct Session {
    tabs: Vec<SavedTab>,
    active: usize,
}

fn session_file() -> PathBuf {
    data_dir().join("session.json")
}

fn load_session() -> Session {
    fs::read_to_string(session_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Lock the shared store. (If a panic ever poisoned the lock we still carry on.)
fn lock(store: &Arc<Mutex<Store>>) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// Accept the address a page reports, or ignore it if it isn't a normal page.
fn accept_url(url: &str) -> Option<String> {
    let url = urls::to_canonical(url);
    (urls::is_web_url(&url) || url == "about:blank" || urls::internal_page(&url).is_some())
        .then_some(url)
}

// ---------------------------------------------------------------------------
// Small system helpers
// ---------------------------------------------------------------------------

/// If `path` already exists, pick "name (1).ext", "name (2).ext", ...
fn unique_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
    for n in 1..1000 {
        let name = match &ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = path.with_file_name(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    path
}

/// Show a file in the system file manager (it is only selected, never run).
fn reveal(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let folder = path.parent().unwrap_or(path);
        let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
    }
}

/// Serves our own pages (lite://history ...). Runs whenever a page asks for one.
fn protocol_handler(
    store: Arc<Mutex<Store>>,
) -> impl Fn(wry::WebViewId, Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> + Send + Sync + 'static
{
    move |_id, request| {
        let page = request.uri().path().trim_matches('/').to_string();
        let html = pages::html(&page, &lock(&store));
        match html {
            Some(body) => Response::builder()
                .header(CONTENT_TYPE, "text/html; charset=utf-8")
                .header("Cache-Control", "no-store")
                .body(Cow::Owned(body.into_bytes()))
                .unwrap_or_default(),
            None => Response::builder()
                .status(404)
                .body(Cow::Borrowed(&b"Not found"[..]))
                .unwrap_or_default(),
        }
    }
}

// ---------------------------------------------------------------------------
// The window + the place where webviews get attached
// ---------------------------------------------------------------------------

/// Wraps the window. On Linux, webviews live inside a GTK container, on
/// Windows and macOS they are child views of the window. This struct hides
/// that difference so the rest of the code doesn't care.
struct Host {
    window: Window,
    #[cfg(target_os = "linux")]
    fixed: gtk::Fixed,
}

impl Host {
    fn new(window: Window) -> Self {
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::*;
            use tao::platform::unix::WindowExtUnix;
            let fixed = gtk::Fixed::new();
            let vbox = window
                .default_vbox()
                .expect("the window has no GTK container");
            vbox.pack_start(&fixed, true, true, 0);
            fixed.show_all();
            Host { window, fixed }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Host { window }
        }
    }

    /// Put a webview (described by `builder`) inside the window.
    fn attach(&self, builder: WebViewBuilder<'_>) -> wry::Result<WebView> {
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewBuilderExtUnix;
            builder.build_gtk(&self.fixed)
        }
        #[cfg(not(target_os = "linux"))]
        {
            builder.build_as_child(&self.window)
        }
    }

    /// Current window size in logical pixels.
    fn size(&self) -> (u32, u32) {
        let s = self
            .window
            .inner_size()
            .to_logical::<u32>(self.window.scale_factor());
        (s.width, s.height)
    }

    fn toolbar_bounds(&self, toolbar_height: u32) -> Rect {
        let (w, _) = self.size();
        Rect {
            position: LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(w, toolbar_height).into(),
        }
    }

    /// The area for web pages: below the toolbar and right of the sidebar.
    fn content_bounds(&self, toolbar_height: u32, left: u32) -> Rect {
        let (w, h) = self.size();
        Rect {
            position: LogicalPosition::new(left, toolbar_height).into(),
            size: LogicalSize::new(w.saturating_sub(left), h.saturating_sub(toolbar_height)).into(),
        }
    }

    fn sidebar_bounds(&self, toolbar_height: u32) -> Rect {
        let (_, h) = self.size();
        Rect {
            position: LogicalPosition::new(0, toolbar_height).into(),
            size: LogicalSize::new(SIDEBAR_WIDTH, h.saturating_sub(toolbar_height)).into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Tabs and the app itself
// ---------------------------------------------------------------------------

struct Tab {
    id: u32,
    /// Always the short form: "https://..." or "lite://history".
    url: String,
    title: String,
    /// `Some` = loaded and using memory. `None` = suspended (just a URL + title).
    webview: Option<WebView>,
    /// Last time this tab was on screen. Used to decide when to suspend it.
    last_active: Instant,
    /// How many ad/tracker requests were blocked on the current page.
    blocked: u32,
    /// Page zoom, 1.0 = 100%.
    zoom: f64,
    /// Pinned tabs stay at the left, small, and come back after a restart.
    pinned: bool,
    /// Private tabs leave no history, no session and no cookies behind.
    private: bool,
}

/// Which extra row is open under the address bar.
#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Extra {
    None,
    Find,
}

/// What we send to the toolbar so it can draw itself.
#[derive(Serialize)]
struct TabView<'a> {
    id: u32,
    title: &'a str,
    url: &'a str,
    active: bool,
    suspended: bool,
    blocked: u32,
    pinned: bool,
    private: bool,
}

#[derive(Serialize)]
struct UiState<'a> {
    tabs: Vec<TabView<'a>>,
    blocker: bool,
    bookmarked: bool,
    extra: Extra,
    find_count: Option<u32>,
    sidebar: bool,
    /// Zoom of the active tab in percent.
    zoom: u32,
    /// Theme and accent colours (a small JSON object).
    theme: serde_json::Value,
    /// The site the active tab is on, and whether the blocker is off there.
    site: String,
    site_exempt: bool,
}

struct App {
    host: Host,
    /// Shared browser profile (cookies, logins, cache) stored on disk.
    web_context: WebContext,
    toolbar: WebView,
    sidebar: WebView,
    sidebar_open: bool,
    proxy: EventLoopProxy<UserEvent>,
    /// Shared (`Rc`) because every tab's navigation handler needs to use it too.
    blocker: Rc<Blocker>,
    /// Bookmarks, history, settings ... Shared with the `lite://` page server.
    store: Arc<Mutex<Store>>,
    tabs: Vec<Tab>,
    active: u32,
    next_id: u32,
    suspend_after: Duration,
    /// True when the session on disk is out of date.
    dirty: bool,
    extra: Extra,
    find_count: Option<u32>,
    /// Recently closed tabs, newest last (for Ctrl+Shift+T).
    closed: Vec<SavedTab>,
    /// The tab right-click menu is open.
    menu_open: bool,
    /// Extra height of the toolbar while the suggestion list is showing.
    suggest_px: u32,
}

impl App {
    fn new(window: Window, proxy: EventLoopProxy<UserEvent>) -> wry::Result<Self> {
        let host = Host::new(window);
        let store = Arc::new(Mutex::new(Store::load(data_dir())));
        let blocker_on = lock(&store).settings.blocker;
        let blocker = Rc::new(Blocker::load(&data_dir(), blocker_on));
        let mut web_context = WebContext::new(Some(data_dir().join("webdata")));

        let ipc_proxy = proxy.clone();
        let builder = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_bounds(host.toolbar_bounds(TOOLBAR_HEIGHT))
            .with_html(include_str!("ui.html"))
            .with_ipc_handler(move |request| {
                if let Ok(msg) = serde_json::from_str::<ToolbarMsg>(request.body()) {
                    let _ = ipc_proxy.send_event(UserEvent::Toolbar(msg));
                }
            });
        // (No wry drag-drop handler here: on Windows it would switch off the
        // in-page tab dragging. ui.html blocks dropped files itself instead.)

        // On Linux, all webviews share one context, and a custom address like
        // lite:// may only be registered ONCE per context. The toolbar is created
        // first, so it does it for everyone. (Windows/macOS: see `spawn_webview`.)
        #[cfg(target_os = "linux")]
        let builder = builder.with_custom_protocol("lite".into(), protocol_handler(store.clone()));

        let toolbar = host.attach(builder)?;

        // The sidebar is its own small page on the left, hidden until opened.
        let side_proxy = proxy.clone();
        let sidebar = host.attach(
            WebViewBuilder::new_with_web_context(&mut web_context)
                .with_bounds(host.sidebar_bounds(TOOLBAR_HEIGHT))
                .with_html(include_str!("sidebar.html"))
                .with_ipc_handler(move |request| {
                    if let Ok(msg) = serde_json::from_str::<ToolbarMsg>(request.body()) {
                        let _ = side_proxy.send_event(UserEvent::Toolbar(msg));
                    }
                })
                .with_drag_drop_handler(|_| true),
        )?;
        let _ = sidebar.set_visible(false);

        let suspend_secs = std::env::var("LITE_SUSPEND_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_SUSPEND_SECS);

        Ok(App {
            host,
            web_context,
            toolbar,
            sidebar,
            sidebar_open: false,
            proxy,
            blocker,
            store,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            suspend_after: Duration::from_secs(suspend_secs),
            dirty: false,
            extra: Extra::None,
            find_count: None,
            closed: Vec::new(),
            menu_open: false,
            suggest_px: 0,
        })
    }

    // ----- small helpers -------------------------------------------------------

    /// Left edge of the page area (the sidebar pushes pages to the right).
    fn left(&self) -> u32 {
        if self.sidebar_open {
            SIDEBAR_WIDTH
        } else {
            0
        }
    }

    fn toolbar_height(&self) -> u32 {
        match self.extra {
            Extra::None => TOOLBAR_HEIGHT,
            _ => TOOLBAR_HEIGHT + EXTRA_ROW_HEIGHT,
        }
    }

    fn home_url(&self) -> String {
        lock(&self.store).home_url()
    }

    /// Turn what you typed into an address, using your chosen search engine.
    fn normalize(&self, input: &str) -> String {
        let store = lock(&self.store);
        urls::normalize_input(input, &store.home_url(), |q| store.search_url(q))
    }

    // ----- starting up ------------------------------------------------------

    /// Open the tabs given on the command line, or else restore last session.
    fn start(&mut self, urls_from_args: Vec<String>) {
        self.apply_blocker_settings();
        if !urls_from_args.is_empty() {
            for url in urls_from_args {
                let url = self.normalize(&url);
                self.open_tab(url);
            }
            return;
        }

        let (startup, startup_url) = {
            let s = &lock(&self.store).settings;
            (s.startup.clone(), s.startup_url.clone())
        };
        match startup.as_str() {
            "newtab" => {
                self.open_tab(urls::canonical("newtab"));
                return;
            }
            "url" if !startup_url.is_empty() => {
                self.open_tab(startup_url);
                return;
            }
            _ => {}
        }
        let session = load_session();
        if session.tabs.is_empty() {
            let home = self.home_url();
            self.open_tab(home);
            return;
        }
        // Restored tabs start out suspended: no RAM is used until you look at them.
        for saved in session.tabs {
            self.add_tab_ex(saved.url, saved.title, saved.pinned, false);
        }
        self.pinned_first();
        let idx = session.active.min(self.tabs.len() - 1);
        let id = self.tabs[idx].id;
        self.switch_tab(id);
    }

    // ----- building webviews ----------------------------------------------

    /// Create the actual web page view for a tab.
    fn spawn_webview(&mut self, id: u32, url: &str) -> wry::Result<WebView> {
        let bounds = self.host.content_bounds(self.toolbar_height(), self.left());
        let (p_ipc, p_nav, p_load, p_title, p_new, p_dl) = (
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
            self.proxy.clone(),
        );
        let nav_blocker = Rc::clone(&self.blocker);
        let private = self.tabs.iter().find(|t| t.id == id).is_some_and(|t| t.private);

        let (strip, upgrade) = {
            let s = &lock(&self.store).settings;
            (s.strip_tracking, s.https_upgrade)
        };
        let link_script = LINK_SCRIPT
            .replace("__STRIP__", if strip { "true" } else { "false" })
            .replace("__UPGRADE__", if upgrade { "true" } else { "false" });

        let builder = WebViewBuilder::new_with_web_context(&mut self.web_context).with_bounds(bounds);
        // An empty private tab shows a small explanation instead of a blank page.
        let builder = builder.with_url(urls::to_real(url));
        let builder = if private && url == "about:blank" {
            // Paint the explanation into the empty page with a script; this
            // works the same on every platform (no special html loading).
            let html = serde_json::to_string(PRIVATE_HTML).unwrap_or_default();
            builder.with_initialization_script_for_main_only(
                format!(
                    "(()=>{{if(location.href!=='about:blank')return;const f=()=>{{document.documentElement.innerHTML={html};document.title='Private tab';}};if(document.readyState==='loading')addEventListener('DOMContentLoaded',f);else f();}})();"
                ),
                true,
            )
        } else {
            builder
        };
        let builder = builder
            .with_initialization_script_for_main_only(TAB_INIT_SCRIPT, true)
            .with_initialization_script_for_main_only(link_script, true)
            .with_incognito(private)
            .with_back_forward_navigation_gestures(true)
            .with_ipc_handler(move |request| {
                // Is this message from one of OUR pages? Only the real
                // lite:// address proves it, a web page can't fake that.
                let trusted = urls::trusted_page(&request.uri().to_string()).is_some();
                let body = request.body();
                if trusted {
                    if let Ok(msg) = serde_json::from_str::<InternalMsg>(body) {
                        let _ = p_ipc.send_event(UserEvent::Internal(id, msg));
                        return;
                    }
                }
                if let Ok(msg) = serde_json::from_str::<TabMsg>(body) {
                    let _ = p_ipc.send_event(UserEvent::Tab(id, msg));
                }
            })
            .with_navigation_handler(move |url| {
                // This runs for the main page AND for iframes.
                // 1) Refuse navigations to ad/tracker domains.
                if nav_blocker.url_blocked(&url) {
                    let _ = p_nav.send_event(UserEvent::Tab(id, TabMsg::Blocked { n: 1 }));
                    return false;
                }
                // 2) Only allow normal web content and our own pages. This
                //    stops pages from opening file:// and other risky schemes.
                urls::is_web_url(&url)
                    || url.starts_with("about:")
                    || url.starts_with("blob:")
                    || urls::internal_page(&url).is_some()
            })
            .with_on_page_load_handler(move |event, url| {
                // Main page only (never iframes): keeps the address bar honest.
                let started = matches!(event, PageLoadEvent::Started);
                let _ = p_load.send_event(UserEvent::PageLoad { id, started, url });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::TitleChanged(id, title));
            })
            .with_new_window_req_handler(move |url, _features| {
                // Links that want a new window become a new tab instead.
                let _ = p_new.send_event(UserEvent::OpenInNewTab(url, private));
                NewWindowResponse::Deny
            })
            .with_download_started_handler(|_url, path| {
                // Save downloads into the Downloads folder (never overwrite a file).
                if let (Some(dir), Some(name)) = (dirs::download_dir(), path.file_name()) {
                    let _ = fs::create_dir_all(&dir);
                    *path = unique_path(dir.join(name));
                }
                true
            })
            .with_download_completed_handler(move |url, path, ok| {
                let _ = p_dl.send_event(UserEvent::DownloadDone { url, path, ok });
            });

        // Windows/macOS: every webview needs the lite:// handler itself.
        #[cfg(not(target_os = "linux"))]
        let builder = builder.with_custom_protocol("lite".into(), protocol_handler(self.store.clone()));

        // Add the ad/tracker blocking script (to every frame) when it's turned on.
        let builder = match self.blocker.script() {
            Some(js) => builder.with_initialization_script(js),
            None => builder,
        };

        self.host.attach(builder)
    }

    // ----- tab operations ---------------------------------------------------

    fn index_of(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Add a tab that isn't loaded yet (no memory used until you open it).
    fn add_suspended_tab(&mut self, url: String, title: String) -> u32 {
        self.add_tab_ex(url, title, false, false)
    }

    fn add_tab_ex(&mut self, url: String, title: String, pinned: bool, private: bool) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            url,
            title,
            webview: None,
            last_active: Instant::now(),
            blocked: 0,
            zoom: 1.0,
            pinned,
            private,
        });
        id
    }

    /// Pinned tabs always sit at the left (the order inside each group is kept).
    fn pinned_first(&mut self) {
        self.tabs.sort_by_key(|t| !t.pinned);
    }

    fn open_private_tab(&mut self) {
        // Private tabs start empty: the address bar takes focus.
        let id = self.add_tab_ex("about:blank".to_string(), String::new(), false, true);
        self.show_tab(id, false);
        self.focus_address_bar();
    }

    fn move_tab(&mut self, id: u32, before: Option<u32>) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let tab = self.tabs.remove(from);
        let at = before
            .and_then(|b| self.index_of(b))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(at, tab);
        self.pinned_first();
        self.push_state();
    }

    fn tab_action(&mut self, id: u32, action: &str) {
        let Some(idx) = self.index_of(id) else {
            return;
        };
        match action {
            "pin" => {
                self.tabs[idx].pinned = !self.tabs[idx].pinned;
                self.pinned_first();
                self.push_state();
            }
            "duplicate" => {
                let (url, title, private) = {
                    let t = &self.tabs[idx];
                    (t.url.clone(), t.title.clone(), t.private)
                };
                let new_id = self.add_tab_ex(url, title, false, private);
                self.show_tab(new_id, true);
            }
            "reload" => {
                self.switch_tab(id);
                if let Some(webview) = self.active_webview() {
                    let _ = webview.reload();
                }
            }
            "sleep" => {
                if id != self.active {
                    self.tabs[idx].webview = None;
                    self.push_state();
                }
            }
            "close" => self.close_tab(id),
            "close_others" => {
                let others: Vec<u32> = self
                    .tabs
                    .iter()
                    .filter(|t| t.id != id && !t.pinned)
                    .map(|t| t.id)
                    .collect();
                for other in others {
                    self.close_tab(other);
                }
                self.switch_tab(id);
            }
            "reopen" => self.reopen_tab(),
            _ => {}
        }
    }

    fn overlay_active(&self) -> bool {
        self.suggest_px != 0 || self.menu_open
    }

    fn open_tab(&mut self, url: String) {
        self.open_tab_with(url, true);
    }

    /// `focus_page` = give keyboard focus to the new page. We pass `false`
    /// when the address bar is about to take focus instead (focusing both in
    /// a row makes the page steal focus back and swallow your first keystroke).
    fn open_tab_with(&mut self, url: String, focus_page: bool) {
        let id = self.add_suspended_tab(url, String::new());
        self.show_tab(id, focus_page);
    }

    fn switch_tab(&mut self, id: u32) {
        self.show_tab(id, true);
    }

    fn show_tab(&mut self, id: u32, focus_page: bool) {
        let Some(new_idx) = self.index_of(id) else {
            return;
        };

        // Hide the tab we're leaving.
        if let Some(old_idx) = self.index_of(self.active) {
            let old = &mut self.tabs[old_idx];
            old.last_active = Instant::now();
            if let Some(webview) = &old.webview {
                let _ = webview.set_visible(false);
            }
        }
        self.active = id;

        // Wake the new tab up if it was suspended (or brand new).
        if self.tabs[new_idx].webview.is_none() {
            let url = self.tabs[new_idx].url.clone();
            match self.spawn_webview(id, &url) {
                Ok(webview) => {
                    let _ = webview.zoom(self.tabs[new_idx].zoom);
                    self.tabs[new_idx].webview = Some(webview);
                }
                Err(err) => eprintln!("could not create tab: {err}"),
            }
        }

        let tab = &mut self.tabs[new_idx];
        tab.last_active = Instant::now();
        if let Some(webview) = &tab.webview {
            let _ = webview.set_visible(true);
            if focus_page {
                let _ = webview.focus();
            }
        }
        self.push_state();
    }

    fn close_tab(&mut self, id: u32) {
        let Some(idx) = self.index_of(id) else {
            return;
        };
        // Removing the tab drops its WebView, which destroys the page and frees memory.
        let gone = self.tabs.remove(idx);
        if !gone.private && gone.url != "about:blank" && gone.url != urls::canonical("newtab") {
            self.closed.push(SavedTab { url: gone.url, title: gone.title, pinned: false });
            if self.closed.len() > 20 {
                self.closed.remove(0);
            }
        }

        if self.tabs.is_empty() {
            let home = self.home_url();
            self.open_tab(home);
        } else if id == self.active {
            let next = self.tabs[idx.min(self.tabs.len() - 1)].id;
            self.switch_tab(next);
        } else {
            self.push_state();
        }
    }

    /// Move to the next (`step = 1`) or previous (`step = -1`) tab, wrapping around.
    fn cycle_tab(&mut self, step: i32) {
        let Some(idx) = self.index_of(self.active) else {
            return;
        };
        let count = self.tabs.len() as i32;
        let next = (idx as i32 + step).rem_euclid(count) as usize;
        let id = self.tabs[next].id;
        self.switch_tab(id);
    }

    fn navigate(&mut self, input: &str) {
        let mut url = self.normalize(input);
        if lock(&self.store).settings.strip_tracking {
            if let Some(clean) = urls::strip_tracking(&url) {
                url = clean;
            }
        }
        let active = self.active;
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active) {
            tab.url = url.clone();
            if let Some(webview) = &tab.webview {
                let _ = webview.load_url(&urls::to_real(&url));
                let _ = webview.focus();
            }
        }
        self.push_state();
    }

    /// The live webview of the tab you're looking at (if any).
    fn active_webview(&self) -> Option<&WebView> {
        self.tabs
            .iter()
            .find(|t| t.id == self.active)
            .and_then(|t| t.webview.as_ref())
    }

    fn focus_address_bar(&self) {
        let _ = self.toolbar.focus();
        let _ = self.toolbar.evaluate_script("window.focusAddress && window.focusAddress()");
    }

    fn new_tab_and_focus_address(&mut self) {
        // The new-tab page is local, so nothing slow can load and interrupt
        // you while you start typing in the address bar.
        self.open_tab_with(urls::canonical("newtab"), false);
        self.focus_address_bar();
    }

    // ----- bookmarks, pages, saved tab sets ---------------------------------

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == self.active) else {
            return;
        };
        if !urls::is_web_url(&tab.url) {
            return; // only real web pages can be bookmarked
        }
        let (url, title) = (tab.url.clone(), tab.title.clone());
        let title = if title.trim().is_empty() {
            url.split("://")
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap_or(&url)
                .to_string()
        } else {
            title
        };
        lock(&self.store).toggle_bookmark(&url, &title);
        self.refresh_internal_pages();
        self.push_state();
    }

    /// Open one of our pages (bookmarks, history, ...), reusing its tab if it's already open.
    fn open_page(&mut self, page: &str) {
        if !urls::PAGES.contains(&page) {
            return;
        }
        let url = urls::canonical(page);
        self.set_extra(Extra::None);
        if let Some(id) = self.tabs.iter().find(|t| t.url == url).map(|t| t.id) {
            self.switch_tab(id);
            self.refresh_internal_pages();
        } else {
            self.open_tab(url);
        }
    }

    /// Bring a saved set of tabs back. The tabs stay asleep until you click them.
    fn open_set(&mut self, id: u64, replace: bool) {
        let Some(set) = lock(&self.store).set_get(id).cloned() else {
            return;
        };
        if set.tabs.is_empty() {
            return;
        }
        if replace {
            self.tabs.clear(); // dropping the tabs frees their pages
        }
        let mut first = None;
        for tab in set.tabs {
            let new_id = self.add_suspended_tab(tab.url, tab.title);
            first.get_or_insert(new_id);
        }
        if let Some(id) = first {
            self.show_tab(id, true);
        }
    }

    /// Keep the facts shown on our pages (number of open tabs, blocker state) current.
    fn sync_ui_info(&self) {
        let mut store = lock(&self.store);
        store.ui_tabs_open = self.tabs.iter().filter(|t| urls::is_web_url(&t.url)).count();
        store.ui_blocker = self.blocker.enabled();
        store.ui_tabs = self
            .tabs
            .iter()
            .map(|t| store::TabInfo {
                id: t.id,
                title: if t.private { "Private tab".to_string() } else { t.title.clone() },
                host: if t.private {
                    String::new()
                } else {
                    blocker::host_of(&t.url).unwrap_or(&t.url).to_string()
                },
                state: if t.id == self.active {
                    "active"
                } else if t.webview.is_some() {
                    "awake"
                } else {
                    "asleep"
                },
                pinned: t.pinned,
                private: t.private,
                idle_secs: t.last_active.elapsed().as_secs(),
            })
            .collect();
    }

    /// Send fresh data to every open lite:// page so it redraws.
    fn refresh_internal_pages(&self) {
        self.sync_ui_info();
        for tab in &self.tabs {
            let (Some(page), Some(webview)) = (urls::internal_page(&tab.url), &tab.webview) else {
                continue;
            };
            let (json, theme) = {
                let store = lock(&self.store);
                (pages::data_json(page, &store), store.theme_json())
            };
            if let Some(json) = json {
                let _ = webview.evaluate_script(&format!(
                    "window.applyTheme && window.applyTheme({theme}); window.setData && window.setData({json})"
                ));
            }
        }
    }

    // ----- find in page -------------------------------------------------------

    fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        self.layout();
        self.push_state();
    }

    /// Change the active tab's zoom. `step`: +1 / -1, or 0 to reset to 100%.
    fn zoom_step(&mut self, step: i32) {
        let Some(idx) = self.index_of(self.active) else {
            return;
        };
        let current = self.tabs[idx].zoom;
        // Find where we are in the list of steps (nearest one), then move.
        let nearest = ZOOM_STEPS
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - current).abs().total_cmp(&(b.1 - current).abs()))
            .map_or(5, |(i, _)| i);
        let target = if step == 0 {
            1.0
        } else {
            let i = (nearest as i32 + step).clamp(0, ZOOM_STEPS.len() as i32 - 1);
            ZOOM_STEPS[i as usize]
        };
        self.tabs[idx].zoom = target;
        if let Some(webview) = &self.tabs[idx].webview {
            let _ = webview.zoom(target);
        }
        // Remember the choice for this site (never for private tabs).
        let site = self.active_site();
        if !site.is_empty() && !self.tabs[idx].private {
            lock(&self.store).set_site_zoom(&site, target);
        }
        self.push_state();
    }

    fn set_extra(&mut self, extra: Extra) {
        let was_find = self.extra == Extra::Find;
        self.extra = extra;
        if extra != Extra::Find {
            self.find_count = None;
            if was_find {
                // Remove the highlighted match and give the page its keyboard back.
                if let Some(webview) = self.active_webview() {
                    let _ = webview.evaluate_script("getSelection() && getSelection().removeAllRanges()");
                    let _ = webview.focus();
                }
            }
        }
        self.layout();
        self.push_state();
        if extra == Extra::Find {
            let _ = self.toolbar.focus();
            let _ = self.toolbar.evaluate_script("window.focusFind && window.focusFind()");
        }
    }

    fn find_text(&self, text: &str) {
        let Some(webview) = self.active_webview() else {
            return;
        };
        let literal = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
        let _ = webview.evaluate_script(&FIND_TEXT_SCRIPT.replace("__TEXT__", &literal));
    }

    fn find_step(&self, text: &str, forward: bool) {
        let Some(webview) = self.active_webview() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let literal = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
        let script = FIND_STEP_SCRIPT
            .replace("__TEXT__", &literal)
            .replace("__BACK__", if forward { "false" } else { "true" });
        let _ = webview.evaluate_script(&script);
    }

    // ----- memory saving ----------------------------------------------------

    /// Destroy the webviews of tabs that have been in the background too long.
    fn suspend_idle_tabs(&mut self) {
        let now = Instant::now();
        let active = self.active;
        let limit = self.suspend_after;
        let mut changed = false;
        for tab in &mut self.tabs {
            let idle = now.duration_since(tab.last_active);
            if tab.id != active && tab.webview.is_some() && idle >= limit {
                tab.webview = None; // <- this frees the page's memory
                changed = true;
            }
        }
        if changed {
            self.push_state();
        }
    }

    // ----- talking to the toolbar -------------------------------------------

    /// Send the current tab list to the toolbar so it can redraw.
    fn push_state(&mut self) {
        self.sync_ui_info();
        let active_url = self
            .tabs
            .iter()
            .find(|t| t.id == self.active)
            .map(|t| t.url.clone())
            .unwrap_or_default();
        self.blocker.set_current(&active_url);
        if active_url == urls::canonical("memory") {
            self.refresh_internal_pages();
        }
        let bookmarked = {
            let store = lock(&self.store);
            self.tabs
                .iter()
                .find(|t| t.id == self.active)
                .is_some_and(|t| store.is_bookmarked(&t.url))
        };
        // Take each lock separately: holding two guards at once would deadlock.
        let theme: serde_json::Value =
            serde_json::from_str(&lock(&self.store).theme_json()).unwrap_or_default();
        let site = self.active_site();
        let site_exempt = lock(&self.store).shield_is_off(&site);
        let state = UiState {
            tabs: self
                .tabs
                .iter()
                .map(|t| TabView {
                    id: t.id,
                    title: &t.title,
                    url: &t.url,
                    active: t.id == self.active,
                    suspended: t.webview.is_none(),
                    blocked: t.blocked,
                    pinned: t.pinned,
                    private: t.private,
                })
                .collect(),
            blocker: self.blocker.enabled(),
            bookmarked,
            extra: self.extra,
            find_count: self.find_count,
            sidebar: self.sidebar_open,
            theme,
            site,
            site_exempt,
            zoom: self
                .tabs
                .iter()
                .find(|t| t.id == self.active)
                .map_or(100, |t| (t.zoom * 100.0).round() as u32),
        };
        if let Ok(json) = serde_json::to_string(&state) {
            let call = format!("window.setState && window.setState({json})");
            let _ = self.toolbar.evaluate_script(&call);
            let _ = self.sidebar.evaluate_script(&call);
        }
        // Show the page title in the window title bar.
        let title = self
            .tabs
            .iter()
            .find(|t| t.id == self.active)
            .map(|t| t.title.trim())
            .filter(|t| !t.is_empty());
        self.host.window.set_title(&match title {
            Some(t) => format!("{t} - Lite Browser"),
            None => "Lite Browser".to_string(),
        });
        self.dirty = true;
    }

    fn save_session(&mut self) {
        let session = Session {
            // Private tabs are never written to disk.
            tabs: self
                .tabs
                .iter()
                .filter(|t| !t.private)
                .map(|t| SavedTab {
                    url: t.url.clone(),
                    title: t.title.clone(),
                    pinned: t.pinned,
                })
                .collect(),
            active: self
                .tabs
                .iter()
                .filter(|t| !t.private)
                .position(|t| t.id == self.active)
                .unwrap_or(0),
        };
        if let Ok(text) = serde_json::to_string_pretty(&session) {
            let _ = fs::write(session_file(), text);
        }
        self.dirty = false;
    }

    fn layout(&self) {
        let toolbar_height = self.toolbar_height();
        let _ = self
            .toolbar
            .set_bounds(self.host.toolbar_bounds(toolbar_height + self.suggest_extra(toolbar_height)));
        let _ = self.sidebar.set_bounds(self.host.sidebar_bounds(toolbar_height));
        let _ = self.sidebar.set_visible(self.sidebar_open);
        for tab in &self.tabs {
            if let Some(webview) = &tab.webview {
                let _ = webview.set_bounds(self.host.content_bounds(toolbar_height, self.left()));
            }
        }
    }

    // ----- handling events --------------------------------------------------

    fn on_user_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::Toolbar(msg) => self.on_toolbar(msg),
            UserEvent::Tab(id, msg) => self.on_tab_msg(id, msg),
            UserEvent::Internal(id, msg) => self.on_internal(id, msg),
            UserEvent::PageLoad { id, started, url } => {
                let Some(accepted) = accept_url(&url) else {
                    return;
                };
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.url = accepted.clone();
                    if started {
                        tab.blocked = 0; // new page, fresh counter
                        if urls::is_web_url(&accepted) {
                            let host = blocker::host_of(&accepted).unwrap_or("").to_ascii_lowercase();
                            let wanted = lock(&self.store).site_zoom(&host).unwrap_or(1.0);
                            if (tab.zoom - wanted).abs() > 0.001 {
                                tab.zoom = wanted;
                                if let Some(webview) = &tab.webview {
                                    let _ = webview.zoom(wanted);
                                }
                            }
                        }
                    } else if urls::is_web_url(&accepted) && !tab.private {
                        lock(&self.store).history_visit(&accepted, &tab.title);
                    }
                    self.push_state();
                }
            }
            UserEvent::TitleChanged(id, title) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.title = title.clone();
                    if urls::is_web_url(&tab.url) && !tab.private {
                        lock(&self.store).history_retitle(&tab.url, &title);
                    }
                    self.push_state();
                }
            }
            UserEvent::OpenInNewTab(mut url, private) => {
                if urls::is_web_url(&url) {
                    let (strip, upgrade) = {
                        let s = &lock(&self.store).settings;
                        (s.strip_tracking, s.https_upgrade)
                    };
                    if strip {
                        url = urls::strip_tracking(&url).unwrap_or(url);
                    }
                    if upgrade {
                        url = urls::upgrade_https(&url).unwrap_or(url);
                    }
                    // A link opened from a private tab stays private.
                    let id = self.add_tab_ex(url, String::new(), false, private);
                    self.show_tab(id, true);
                }
            }
            UserEvent::DownloadDone { url, path, ok } => {
                let (name, full) = match &path {
                    Some(p) => (
                        p.file_name().map(|n| n.to_string_lossy().into_owned()),
                        p.display().to_string(),
                    ),
                    None => (None, String::new()),
                };
                let name = name.unwrap_or_else(|| {
                    url.rsplit('/')
                        .next()
                        .filter(|n| !n.is_empty())
                        .unwrap_or("download")
                        .to_string()
                });
                lock(&self.store).download_add(&name, &full, &url, ok);
                self.refresh_internal_pages();
            }
            UserEvent::Tick => {
                self.suspend_idle_tabs();
                lock(&self.store).flush();
                if self.dirty {
                    self.save_session();
                }
            }
        }
    }

    fn on_toolbar(&mut self, msg: ToolbarMsg) {
        match msg {
            ToolbarMsg::Ready => self.push_state(),
            ToolbarMsg::NewTab => self.new_tab_and_focus_address(),
            ToolbarMsg::CloseTab { id } => self.close_tab(id),
            ToolbarMsg::CloseTabActive => self.close_tab(self.active),
            ToolbarMsg::SwitchTab { id } => self.switch_tab(id),
            ToolbarMsg::NextTab => self.cycle_tab(1),
            ToolbarMsg::PrevTab => self.cycle_tab(-1),
            ToolbarMsg::Navigate { input } => self.navigate(&input),
            ToolbarMsg::Back => self.go_back(),
            ToolbarMsg::Forward => self.go_forward(),
            ToolbarMsg::Reload => self.reload(),
            ToolbarMsg::Home => {
                let home = self.home_url();
                self.navigate(&home);
            }
            ToolbarMsg::ToggleBlocker => self.toggle_blocker(),
            ToolbarMsg::ToggleBookmark => self.toggle_bookmark(),
            ToolbarMsg::Open { page } => self.open_page(&page),
            ToolbarMsg::ToggleSidebar => self.toggle_sidebar(),
            ToolbarMsg::ZoomIn => self.zoom_step(1),
            ToolbarMsg::ZoomOut => self.zoom_step(-1),
            ToolbarMsg::ZoomReset => self.zoom_step(0),
            ToolbarMsg::ReopenTab => self.reopen_tab(),
            ToolbarMsg::NewPrivateTab => self.open_private_tab(),
            ToolbarMsg::Reader => {
                let theme: serde_json::Value =
                    serde_json::from_str(&lock(&self.store).theme_json()).unwrap_or_default();
                let field = |k: &str| theme[k].as_str().unwrap_or("").to_string();
                let script = READER_SCRIPT
                    .replace("__THEME__", &field("theme"))
                    .replace("__AD__", &field("ad"))
                    .replace("__AL__", &field("al"));
                if urls::is_web_url(&self.tabs.iter().find(|t| t.id == self.active).map(|t| t.url.clone()).unwrap_or_default()) {
                    if let Some(webview) = self.active_webview() {
                        let _ = webview.evaluate_script(&script);
                    }
                }
            }
            ToolbarMsg::Overlay { open } => {
                self.menu_open = open;
                self.layout();
                self.sync_page_visibility();
            }
            ToolbarMsg::TabAction { id, action } => {
                self.menu_open = false;
                self.layout();
                self.sync_page_visibility();
                self.tab_action(id, &action);
            }
            ToolbarMsg::MoveTab { id, before } => self.move_tab(id, before),
            ToolbarMsg::ToggleSiteShield => self.toggle_site_shield(),
            ToolbarMsg::Suggest { text } => self.suggest(&text),
            ToolbarMsg::SuggestClose => self.close_suggestions(),
            ToolbarMsg::FindOpen => self.set_extra(Extra::Find),
            ToolbarMsg::FindClose => self.set_extra(Extra::None),
            ToolbarMsg::FindText { text } => self.find_text(&text),
            ToolbarMsg::Find { text, forward } => self.find_step(&text, forward),
        }
    }

    /// Turn the blocker on/off. The blocking script is baked into each page
    /// when it's created, so we destroy all pages and re-create the one you
    /// are looking at (the others are rebuilt lazily when you switch to them).
    fn toggle_blocker(&mut self) {
        let on = !self.blocker.enabled();
        self.blocker.set_enabled(on);
        {
            let mut store = lock(&self.store);
            store.settings.blocker = on;
            store.save_settings();
        }
        self.rebuild_tabs();
    }

    /// Destroy every page and re-create the one you are looking at (the others
    /// are rebuilt when you switch to them). Needed when a setting that is baked
    /// into the page scripts changes.
    fn rebuild_tabs(&mut self) {
        self.apply_blocker_settings();
        for tab in &mut self.tabs {
            tab.webview = None;
            tab.blocked = 0;
        }
        self.show_tab(self.active, true);
    }

    fn apply_blocker_settings(&self) {
        let exempt = lock(&self.store).settings.shield_off.clone();
        self.blocker.set_exempt(&exempt);
    }

    fn reopen_tab(&mut self) {
        if let Some(tab) = self.closed.pop() {
            let id = self.add_suspended_tab(tab.url, tab.title);
            self.show_tab(id, true);
        }
    }

    fn active_site(&self) -> String {
        self.tabs
            .iter()
            .find(|t| t.id == self.active)
            .filter(|t| urls::is_web_url(&t.url))
            .and_then(|t| blocker::host_of(&t.url).map(str::to_ascii_lowercase))
            .unwrap_or_default()
    }

    fn toggle_site_shield(&mut self) {
        let site = self.active_site();
        if site.is_empty() {
            return;
        }
        {
            let mut store = lock(&self.store);
            let off = store.shield_is_off(&site);
            store.set_shield_off(&site, !off);
        }
        self.rebuild_tabs();
    }

    fn suggest(&mut self, text: &str) {
        let list = lock(&self.store).suggest(text, 6);
        self.suggest_px = if list.is_empty() { 0 } else { 12 + 40 * list.len() as u32 };
        let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
        let _ = self
            .toolbar
            .evaluate_script(&format!("window.setSuggest && window.setSuggest({json})"));
        self.layout();
        self.sync_page_visibility();
    }

    /// While suggestions show, the toolbar covers the whole window (the page is hidden).
    fn suggest_extra(&self, toolbar_height: u32) -> u32 {
        if !self.overlay_active() {
            0
        } else {
            self.host.size().1.saturating_sub(toolbar_height)
        }
    }

    fn close_suggestions(&mut self) {
        if self.suggest_px != 0 {
            self.suggest_px = 0;
            let _ = self.toolbar.evaluate_script("window.setSuggest && window.setSuggest([])");
            self.layout();
            self.sync_page_visibility();
        }
    }

    /// While the suggestion list is open it sits on top of the page area, so the page is hidden.
    fn sync_page_visibility(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.set_visible(!self.overlay_active());
        }
    }

    fn on_internal(&mut self, _tab_id: u32, msg: InternalMsg) {
        match msg {
            InternalMsg::BookmarkRemove { id } => lock(&self.store).bookmark_remove(id),
            InternalMsg::HistoryRemove { id } => lock(&self.store).history_remove(id),
            InternalMsg::HistoryClear => lock(&self.store).history_clear(),
            InternalMsg::DownloadShow { id } => {
                // The page only names a download; WE look up the real path.
                let path = lock(&self.store).download_path(id);
                if let Some(path) = path {
                    reveal(&path);
                }
            }
            InternalMsg::DownloadRemove { id } => lock(&self.store).download_remove(id),
            InternalMsg::DownloadsClear => lock(&self.store).downloads_clear(),
            InternalMsg::SetSave { name } => {
                let tabs: Vec<SavedTab> = self
                    .tabs
                    .iter()
                    .filter(|t| urls::is_web_url(&t.url) && !t.private)
                    .map(|t| SavedTab {
                        url: t.url.clone(),
                        title: t.title.clone(),
                        pinned: t.pinned,
                    })
                    .collect();
                lock(&self.store).set_save(&name, tabs);
            }
            InternalMsg::SetOpen { id, replace } => {
                self.open_set(id, replace);
                self.refresh_internal_pages();
                return;
            }
            InternalMsg::SetDelete { id } => lock(&self.store).set_delete(id),
            InternalMsg::SetEngine { key } => lock(&self.store).set_engine(&key),
            InternalMsg::SetCustomSearch { url } => lock(&self.store).set_custom_search(&url),
            InternalMsg::ToggleBlocker => {
                self.toggle_blocker();
                return;
            }
            InternalMsg::SetTheme { value } => lock(&self.store).set_theme(&value),
            InternalMsg::SetAccent { value } => lock(&self.store).set_accent(&value),
            InternalMsg::SetPrivacy { key, on } => {
                lock(&self.store).set_privacy(&key, on);
                // The link-cleaning script is baked into each page when it is
                // created, so rebuild the pages to apply the new choice.
                self.rebuild_tabs();
                return;
            }
            InternalMsg::ShieldRemove { host } => {
                lock(&self.store).set_shield_off(&host, false);
                self.rebuild_tabs();
                return;
            }
            InternalMsg::NewtabGo { input } => {
                self.navigate(&input);
                return;
            }
            InternalMsg::SetStartup { mode, url } => lock(&self.store).set_startup(&mode, &url),
            InternalMsg::SleepTab { id } => {
                self.tab_action(id, "sleep");
            }
            InternalMsg::SleepOthers => {
                let ids: Vec<u32> = self.tabs.iter().filter(|t| t.id != self.active).map(|t| t.id).collect();
                for id in ids {
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                        t.webview = None;
                    }
                }
            }
            InternalMsg::GotoTab { id } => {
                self.switch_tab(id);
                return;
            }
            InternalMsg::ExportBackup => {
                let text = lock(&self.store).export_backup();
                if let Some(dir) = dirs::download_dir() {
                    let _ = fs::create_dir_all(&dir);
                    let path = unique_path(dir.join("lite-browser-backup.json"));
                    let ok = fs::write(&path, text).is_ok();
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let mut store = lock(&self.store);
                    store.download_add(&name, &path.to_string_lossy(), "", ok);
                    store.import_note = if ok {
                        format!("Backup saved to your Downloads folder as {name}.")
                    } else {
                        "Could not write the backup file.".to_string()
                    };
                }
            }
            InternalMsg::ImportBackup { text } => {
                let result = if text.len() < 5_000_000 {
                    lock(&self.store).import_backup(&text)
                } else {
                    Err("That file is too big to be a backup.".to_string())
                };
                lock(&self.store).import_note = result.unwrap_or_else(|e| e);
            }
            InternalMsg::ImportBookmarks { items } => {
                let mut store = lock(&self.store);
                let added = items
                    .iter()
                    .take(10_000)
                    .filter(|b| store.bookmark_add(&b.title, &b.url))
                    .count();
                store.import_note = format!("Imported {added} new bookmarks.");
            }
            InternalMsg::OpenDefaultApps => {
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("cmd")
                        .raw_arg("/c start ms-settings:defaultapps")
                        .creation_flags(0x0800_0000) // no console window
                        .spawn();
                }
            }
            InternalMsg::SetBackground { data } => {
                // Only a JPEG we can decode, and not too big (the page shrinks it first).
                let bytes = data
                    .strip_prefix("data:image/jpeg;base64,")
                    .filter(|_| data.len() < 12_000_000)
                    .and_then(b64::decode)
                    .filter(|b| b.starts_with(&[0xff, 0xd8, 0xff]));
                if let Some(bytes) = bytes {
                    lock(&self.store).set_background(&bytes);
                }
            }
            InternalMsg::ClearBackground => lock(&self.store).clear_background(),
            InternalMsg::ClearSiteData => {
                if let Some(webview) = self.active_webview() {
                    let _ = webview.clear_all_browsing_data();
                }
            }
        }
        self.refresh_internal_pages();
        self.push_state();
    }

    fn on_tab_msg(&mut self, id: u32, msg: TabMsg) {
        // Ignore anything from tabs that aren't the one on screen.
        if id != self.active {
            return;
        }
        match msg {
            TabMsg::Url { url } => {
                if let Some(accepted) = accept_url(&url) {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.url = accepted;
                        self.push_state();
                    }
                }
            }
            TabMsg::Blocked { n } => {
                // A page could lie about this, so keep it within reason.
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.blocked = tab.blocked.saturating_add(n.min(1000));
                    self.push_state();
                }
            }
            TabMsg::FindCount { n } => {
                if self.extra == Extra::Find {
                    self.find_count = Some(n.min(9999));
                    self.push_state();
                }
            }
            TabMsg::Shortcut { action } => match action {
                Shortcut::NewTab => self.new_tab_and_focus_address(),
                Shortcut::CloseTab => self.close_tab(id),
                Shortcut::FocusAddress => self.focus_address_bar(),
                Shortcut::NextTab => self.cycle_tab(1),
                Shortcut::PrevTab => self.cycle_tab(-1),
                Shortcut::Reload => self.reload(),
                Shortcut::Back => self.go_back(),
                Shortcut::Forward => self.go_forward(),
                Shortcut::Bookmark => self.toggle_bookmark(),
                Shortcut::Find => self.set_extra(Extra::Find),
                Shortcut::History => self.open_page("history"),
                Shortcut::Downloads => self.open_page("downloads"),
                Shortcut::Bookmarks => self.open_page("bookmarks"),
                Shortcut::Sidebar => self.toggle_sidebar(),
                Shortcut::ZoomIn => self.zoom_step(1),
                Shortcut::ZoomOut => self.zoom_step(-1),
                Shortcut::ZoomReset => self.zoom_step(0),
                Shortcut::ReopenTab => self.reopen_tab(),
                Shortcut::PrivateTab => self.open_private_tab(),
            },
        }
    }

    fn go_back(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.back()");
        }
    }

    fn go_forward(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.forward()");
        }
    }

    fn reload(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.reload();
        }
    }
}

// ---------------------------------------------------------------------------
// main: set everything up and run forever
// ---------------------------------------------------------------------------

/// The window icon (64x64 raw RGBA pixels, made from assets/logo.svg).
fn window_icon() -> Option<Icon> {
    Icon::from_rgba(include_bytes!("../assets/icon_64.rgba").to_vec(), 64, 64).ok()
}

fn main() -> wry::Result<()> {
    // The event loop is the heart of any GUI app: it waits for things to
    // happen (clicks, resizes, our own messages) and hands them to us.
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Lite Browser")
        .with_window_icon(window_icon())
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .build(&event_loop)
        .expect("could not create the window");

    let mut app = App::new(window, proxy.clone())?;
    app.start(std::env::args().skip(1).collect());

    // A background thread that pokes the event loop every 15 seconds.
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        if proxy.send_event(UserEvent::Tick).is_err() {
            break; // the app has exited
        }
    });

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait; // sleep until something happens

        match event {
            Event::UserEvent(user_event) => app.on_user_event(user_event),
            Event::WindowEvent {
                event: WindowEvent::Resized(_),
                ..
            } => app.layout(),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                app.save_session();
                lock(&app.store).flush();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
