//! The browser's own pages: lite://bookmarks, lite://history, lite://downloads,
//! lite://sets (saved tabs) and lite://settings.
//!
//! Each page is plain HTML + JavaScript produced here. The data is embedded in
//! the page as JSON, and the page draws itself from it. When something changes,
//! Rust sends fresh data to the open page (`window.setData(...)`).

use serde_json::{json, Value};

use crate::store::{Store, ACCENTS, ENGINES};

pub fn title(page: &str) -> &'static str {
    match page {
        "bookmarks" => "Bookmarks",
        "history" => "History",
        "downloads" => "Downloads",
        "sets" => "Saved tabs",
        "settings" => "Settings",
        "newtab" => "New tab",
        "memory" => "Tabs and memory",
        _ => "Lite Browser",
    }
}

/// The data a page shows, as JSON text that is safe to embed inside <script>.
pub fn data_json(page: &str, store: &Store) -> Option<String> {
    let value: Value = match page {
        "bookmarks" => json!(store.bookmarks.iter().rev().collect::<Vec<_>>()),
        "history" => json!(store.history.iter().rev().collect::<Vec<_>>()),
        "downloads" => json!(store.downloads.iter().rev().collect::<Vec<_>>()),
        "sets" => json!({
            "tabs_open": store.ui_tabs_open,
            "sets": store.sets.iter().rev().collect::<Vec<_>>(),
        }),
        "memory" => json!({
            "tabs": store.ui_tabs,
            "awake": store.ui_tabs.iter().filter(|t| t.state != "asleep").count(),
            "asleep": store.ui_tabs.iter().filter(|t| t.state == "asleep").count(),
        }),
        "newtab" => {
            // Newest bookmarks, and recent pages (each address once).
            let mut seen = std::collections::HashSet::new();
            let recent: Vec<_> = store
                .history
                .iter()
                .rev()
                .filter(|h| seen.insert(h.url.clone()))
                .take(8)
                .collect();
            let engine = ENGINES
                .iter()
                .find(|e| e.key == store.settings.engine)
                .map_or("your search engine", |e| e.name);
            json!({
                "engine": engine,
                "bookmarks": store.bookmarks.iter().rev().take(8).collect::<Vec<_>>(),
                "recent": recent,
                "background": store.background_data_url(),
            })
        }
        "settings" => json!({
            "engine": store.settings.engine,
            "custom": store.settings.custom_search,
            "engines": ENGINES.iter().map(|e| json!({"key": e.key, "name": e.name})).collect::<Vec<_>>(),
            "blocker": store.ui_blocker,
            "dir": store.dir_display(),
            "theme": store.settings.theme,
            "accent": store.settings.accent,
            "accents": ACCENTS.iter().map(|a| json!({"key": a.0, "dark": a.1, "light": a.2})).collect::<Vec<_>>(),
            "strip_tracking": store.settings.strip_tracking,
            "https_upgrade": store.settings.https_upgrade,
            "shield_off": store.settings.shield_off,
            "has_background": store.has_background(),
            "startup": store.settings.startup,
            "startup_url": store.settings.startup_url,
            "import_note": store.import_note,
            "version": env!("CARGO_PKG_VERSION"),
            "author": env!("CARGO_PKG_AUTHORS"),
            "shortcuts": crate::urls::SHORTCUTS.iter().map(|s| json!({"key": s.0, "name": s.1})).collect::<Vec<_>>(),
        }),
        _ => return None,
    };
    // Titles come from web pages, so make sure nothing can close the <script> tag.
    Some(
        value
            .to_string()
            .replace("</", "<\\/")
            .replace("<!--", "<\\!--"),
    )
}

/// The full HTML document for a page.
pub fn html(page: &str, store: &Store) -> Option<String> {
    let data = data_json(page, store)?;
    let script = match page {
        "bookmarks" => BOOKMARKS_JS,
        "history" => HISTORY_JS,
        "downloads" => DOWNLOADS_JS,
        "sets" => SETS_JS,
        "settings" => SETTINGS_JS,
        "newtab" => NEWTAB_JS,
        "memory" => MEMORY_JS,
        _ => return None,
    };
    // The data goes in LAST so text inside it can never be mistaken for a placeholder.
    let theme: Value = serde_json::from_str(&store.theme_json()).unwrap_or_default();
    let field = |k: &str| theme[k].as_str().unwrap_or("").to_string();
    Some(
        SHELL
            .replace("__THEME__", &field("theme"))
            .replace("__AD__", &field("ad"))
            .replace("__AL__", &field("al"))
            .replace("__TITLE__", title(page))
            .replace("__CSS__", CSS)
            .replace("__PRELUDE__", PRELUDE)
            .replace("__PAGE__", script)
            .replace("__DATA__", &data),
    )
}

const SHELL: &str = r#"<!doctype html>
<html lang="en" data-theme="__THEME__" style="--accent-d:__AD__;--accent-l:__AL__"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>__TITLE__</title>
<style>__CSS__</style></head>
<body><main><h1>__TITLE__</h1><div id="app"></div></main>
<script>
__PRELUDE__
__PAGE__
render();
</script></body></html>"#;

const CSS: &str = r#"
:root{color-scheme:dark;--bg:#1b1c20;--card:#25272c;--hover:#2d3036;--fg:#e8eaed;--muted:#9aa0a6;--accent:var(--accent-d,#8ab4f8);--on-accent:#111;--danger:#f28b82;--line:#33363d}
:root[data-theme=light]{color-scheme:light;--bg:#f6f7f9;--card:#fff;--hover:#eceef2;--fg:#1f2328;--muted:#5f6670;--accent:var(--accent-l,#1a5fd0);--on-accent:#fff;--danger:#c62828;--line:#dcdfe5}
@media (prefers-color-scheme:light){:root[data-theme=system]{color-scheme:light;--bg:#f6f7f9;--card:#fff;--hover:#eceef2;--fg:#1f2328;--muted:#5f6670;--accent:var(--accent-l,#1a5fd0);--on-accent:#fff;--danger:#c62828;--line:#dcdfe5}}
*{box-sizing:border-box}
html,body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.45 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:860px;margin:0 auto;padding:28px 20px 60px}
h1{font-size:22px;font-weight:600;margin:0 0 18px}
h2{font-size:12px;letter-spacing:.06em;text-transform:uppercase;color:var(--muted);margin:26px 0 8px}
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}
.bar{display:flex;gap:10px;align-items:center;margin-bottom:14px}
.search,.text{width:100%;padding:10px 14px;border-radius:10px;border:1px solid var(--line);background:var(--card);color:var(--fg);font:inherit;outline:none}
.search:focus,.text:focus{border-color:var(--accent)}
.hero{text-align:center;padding:9vh 0 22px}
.hero .brand{font-size:34px;margin:0 0 22px;font-weight:650}
body.newtab main>h1{display:none}
.search.big{max-width:560px;padding:14px 20px;border-radius:26px;font-size:16px}
.tiles{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:12px}
.tile{display:flex;flex-direction:column;gap:4px;padding:14px;border-radius:12px;background:var(--card);border:1px solid var(--line);color:var(--fg);text-decoration:none;min-width:0}
.tile:hover{background:var(--hover)}
.tile .ico{width:34px;height:34px;border-radius:9px;background:var(--accent);color:var(--on-accent);display:flex;align-items:center;justify-content:center;font-weight:700;margin-bottom:6px}
.tile .tt,.tile .tu{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.tile .tu{color:var(--muted);font-size:12px}
html.has-bg{background-size:cover;background-position:center;background-repeat:no-repeat;background-attachment:fixed;min-height:100%}
body.has-bg{background:transparent}
body.has-bg .brand,body.has-bg h2{color:#fff;text-shadow:0 2px 14px rgba(0,0,0,.7)}
body.has-bg .tile{background:rgba(18,18,22,.55);backdrop-filter:blur(10px);-webkit-backdrop-filter:blur(10px);color:#fff;border-color:rgba(255,255,255,.18)}
body.has-bg .tile .tu{color:rgba(255,255,255,.7)}
body.has-bg .empty{color:#fff}
.row{display:flex;align-items:center;gap:12px;padding:10px 12px;border-radius:10px}
.row:hover{background:var(--card)}
.main{flex:1;min-width:0}
.main a,.name{display:block;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.name{font-weight:600}
.sub{color:var(--muted);font-size:12px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.time{color:var(--muted);font-size:12px;width:54px;flex:none}
.btn{border:1px solid var(--line);background:var(--card);color:var(--fg);padding:7px 12px;border-radius:8px;font:inherit;cursor:pointer;white-space:nowrap}
.btn:hover:not(:disabled){background:var(--hover)}
.btn:disabled{opacity:.45;cursor:default}
.btn.primary{background:var(--accent);color:var(--on-accent);border-color:transparent}
:root[data-theme=midnight]{--bg:#000;--card:#0d0d0f;--hover:#17171b;--line:#222226}
:root[data-theme=ocean]{--bg:#0b1622;--card:#112233;--hover:#18304a;--line:#1f3a56}
:root[data-theme=forest]{--bg:#0d1a13;--card:#13271c;--hover:#1b3626;--line:#244632}
.swatches{display:flex;gap:10px;flex-wrap:wrap;margin-top:10px}
.swatch{width:30px;height:30px;border-radius:50%;border:2px solid transparent;cursor:pointer;padding:0;outline-offset:2px}
.swatch.on{border-color:var(--fg)}
.toggle{display:flex;align-items:center;gap:10px;padding:7px 2px;cursor:pointer}
.chips{display:flex;flex-wrap:wrap;gap:8px;margin-top:8px}
.chip{display:inline-flex;align-items:center;gap:6px;padding:4px 6px 4px 12px;border-radius:14px;background:var(--hover);font-size:13px}
.btn.ghost{background:transparent;border-color:transparent;color:var(--muted)}
.btn.ghost:hover{color:var(--fg)}
.btn.danger{color:var(--danger)}
.empty{color:var(--muted);padding:24px 4px}
.card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:14px 16px;margin-bottom:14px}
.choice{display:flex;align-items:center;gap:10px;padding:7px 2px}
.note{color:var(--muted);font-size:12.5px;margin:6px 0 0}
.err{color:var(--danger);font-size:12.5px;margin:6px 0 0;min-height:1em}
code{background:var(--card);padding:1px 6px;border-radius:5px}
details summary{cursor:pointer;color:var(--muted);font-size:12px;margin-top:4px}
details ul{margin:6px 0 0;padding-left:18px;color:var(--muted);font-size:12.5px}
"#;

const PRELUDE: &str = r#"
const send = (m) => window.ipc.postMessage(JSON.stringify(m));
const $ = (id) => document.getElementById(id);
// Build an element. Text is always added as text (never as HTML).
const el = (tag, attrs = {}, ...kids) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (v !== false && v != null) e.setAttribute(k, v);
  }
  for (const kid of kids) e.append(kid);
  return e;
};
const host = (u) => { try { return new URL(u).host; } catch (_) { return u; } };
const link = (url, text) => el('a', { href: /^https?:\/\//i.test(url) ? url : null }, text || url);
const fmtTime = (t) => new Date(t * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const fmtDate = (t) => new Date(t * 1000).toLocaleDateString([], { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' });
const fmtFull = (t) => new Date(t * 1000).toLocaleString();
// A button that needs a second click within 3 seconds (no pop-up dialogs in this browser).
function twoStep(btn, action) {
  let armed = false, timer = 0;
  const label = btn.textContent;
  btn.addEventListener('click', () => {
    if (!armed) {
      armed = true; btn.textContent = 'Click again to confirm';
      timer = setTimeout(() => { armed = false; btn.textContent = label; }, 3000);
    } else {
      clearTimeout(timer); armed = false; btn.textContent = label; action();
    }
  });
  return btn;
}
// Theme: applied from the start (see <html>) and whenever Rust sends a change.
window.applyTheme = (t) => {
  const r = document.documentElement;
  r.dataset.theme = t.theme;
  r.style.setProperty('--accent-d', t.ad);
  r.style.setProperty('--accent-l', t.al);
};
let DATA = __DATA__;
let built = false;
window.setData = (d) => { DATA = d; render(); };
function render() { if (!built) { build(); built = true; } update(); }
"#;

const MEMORY_JS: &str = r#"
function build() {
  $('app').append(el('p', { id: 'sum', class: 'note', style: 'font-size:14px;margin:0 0 14px' }), el('div', { id: 'list' }));
}
const STATE = { active: 'Showing', awake: 'Awake', asleep: 'Asleep' };
function update() {
  $('sum').textContent = DATA.tabs.length + ' tabs: ' + DATA.awake + ' awake, ' + DATA.asleep +
    ' asleep. Asleep tabs use almost no memory; they wake up when you click them. Idle tabs fall asleep by themselves after a few minutes.';
  const rows = DATA.tabs.map((t) => el('div', { class: 'row' },
    el('div', { class: 'main' },
      el('a', { href: '#', onclick: (e) => { e.preventDefault(); send({ cmd: 'goto_tab', id: t.id }); } }, (t.pinned ? '\ud83d\udccc ' : '') + (t.title || t.host || 'New tab')),
      el('div', { class: 'sub' }, STATE[t.state] + (t.host ? ' \u00b7 ' + t.host : '') + (t.state === 'awake' ? ' \u00b7 idle ' + Math.floor(t.idle_secs / 60) + ' min' : ''))),
    t.state === 'awake' ? el('button', { class: 'btn ghost', onclick: () => send({ cmd: 'sleep_tab', id: t.id }) }, 'Put to sleep') : el('span')));
  const sleepAll = DATA.awake > 1
    ? el('div', { class: 'bar' }, el('button', { class: 'btn', onclick: () => send({ cmd: 'sleep_others' }) }, 'Put all other tabs to sleep'))
    : el('span');
  $('list').replaceChildren(sleepAll, ...rows);
}
"#;

const NEWTAB_JS: &str = r#"
function tiles(title, items) {
  if (!items.length) return [];
  return [el('h2', {}, title), el('div', { class: 'tiles' }, ...items.map((b) =>
    el('a', { class: 'tile', href: /^https?:\/\//i.test(b.url) ? b.url : null },
      el('span', { class: 'ico' }, (host(b.url).replace(/^www\./, '')[0] || '?').toUpperCase()),
      el('span', { class: 'tt' }, b.title || host(b.url)),
      el('span', { class: 'tu' }, host(b.url)))))];
}
function build() {
  document.body.classList.add('newtab');
  $('app').append(
    el('div', { class: 'hero' },
      el('div', { class: 'brand' }, 'Lite Browser'),
      el('form', { onsubmit: (e) => {
          e.preventDefault();
          const v = $('q').value.trim();
          if (v) send({ cmd: 'newtab_go', input: v });
        } },
        el('input', { id: 'q', class: 'search big', placeholder: 'Search with ' + DATA.engine + ' or type an address' }))),
    el('div', { id: 'tiles' }));
}
function update() {
  document.body.classList.toggle('has-bg', !!DATA.background);
  document.documentElement.classList.toggle('has-bg', !!DATA.background);
  document.documentElement.style.backgroundImage = DATA.background ? 'url(' + DATA.background + ')' : '';
  $('tiles').replaceChildren(...tiles('Bookmarks', DATA.bookmarks), ...tiles('Recently visited', DATA.recent));
  if (!DATA.bookmarks.length && !DATA.recent.length) {
    $('tiles').replaceChildren(el('p', { class: 'empty' }, 'Pages you bookmark or visit will show up here.'));
  }
}
"#;

const BOOKMARKS_JS: &str = r#"
let q = '';
function build() {
  $('app').append(
    el('div', { class: 'bar' }, el('input', { class: 'search', placeholder: 'Search bookmarks', oninput: (e) => { q = e.target.value.toLowerCase(); update(); } })),
    el('div', { id: 'list' }));
}
function update() {
  const rows = DATA.filter((b) => (b.title + ' ' + b.url).toLowerCase().includes(q)).map((b) =>
    el('div', { class: 'row' },
      el('div', { class: 'main' }, link(b.url, b.title || b.url), el('div', { class: 'sub' }, host(b.url))),
      el('button', { class: 'btn ghost', onclick: () => send({ cmd: 'bookmark_remove', id: b.id }) }, 'Remove')));
  $('list').replaceChildren(...(rows.length ? rows
    : [el('p', { class: 'empty' }, DATA.length ? 'No matches.' : 'No bookmarks yet. Click the star next to the address bar to add one.')]));
}
"#;

const HISTORY_JS: &str = r#"
let q = '';
const LIMIT = 500;
function build() {
  $('app').append(
    el('div', { class: 'bar' },
      el('input', { class: 'search', placeholder: 'Search history', oninput: (e) => { q = e.target.value.toLowerCase(); update(); } }),
      twoStep(el('button', { class: 'btn danger' }, 'Clear all'), () => send({ cmd: 'history_clear' }))),
    el('div', { id: 'list' }));
}
function update() {
  const all = DATA.filter((h) => (h.title + ' ' + h.url).toLowerCase().includes(q));
  const shown = all.slice(0, LIMIT);
  const out = [];
  let day = '';
  for (const h of shown) {
    const d = fmtDate(h.time);
    if (d !== day) { day = d; out.push(el('h2', {}, d)); }
    out.push(el('div', { class: 'row' },
      el('div', { class: 'time' }, fmtTime(h.time)),
      el('div', { class: 'main' }, link(h.url, h.title || h.url), el('div', { class: 'sub' }, host(h.url))),
      el('button', { class: 'btn ghost', onclick: () => send({ cmd: 'history_remove', id: h.id }) }, 'Remove')));
  }
  if (!shown.length) out.push(el('p', { class: 'empty' }, DATA.length ? 'No matches.' : 'No history yet.'));
  if (all.length > LIMIT) out.push(el('p', { class: 'note' }, 'Showing the newest ' + LIMIT + ' of ' + all.length + '. Use search to find older pages.'));
  $('list').replaceChildren(...out);
}
"#;

const DOWNLOADS_JS: &str = r#"
function build() {
  $('app').append(
    el('div', { class: 'bar' }, el('div', { style: 'flex:1' }),
      twoStep(el('button', { class: 'btn danger', id: 'clear' }, 'Clear list'), () => send({ cmd: 'downloads_clear' }))),
    el('div', { id: 'list' }),
    el('p', { class: 'note' }, 'Clearing the list never deletes the files themselves.'));
}
function update() {
  $('clear').disabled = !DATA.length;
  const rows = DATA.map((d) =>
    el('div', { class: 'row' },
      el('div', { class: 'main' },
        el('span', { class: 'name' }, d.name),
        el('div', { class: 'sub' }, (d.ok ? '' : 'Failed · ') + fmtFull(d.time) + ' · ' + host(d.url))),
      d.ok ? el('button', { class: 'btn', onclick: () => send({ cmd: 'download_show', id: d.id }) }, 'Show in folder') : '',
      el('button', { class: 'btn ghost', onclick: () => send({ cmd: 'download_remove', id: d.id }) }, 'Remove')));
  $('list').replaceChildren(...(rows.length ? rows : [el('p', { class: 'empty' }, 'No downloads yet.')]));
}
"#;

const SETS_JS: &str = r#"
function build() {
  const input = el('input', { class: 'text', id: 'name', maxlength: '60', placeholder: 'Name, for example: Trip planning' });
  const save = () => { send({ cmd: 'set_save', name: input.value }); input.value = ''; };
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') save(); });
  $('app').append(
    el('div', { class: 'card' },
      el('div', { id: 'info', class: 'note', style: 'margin:0 0 10px' }),
      el('div', { class: 'bar', style: 'margin:0' }, input, el('button', { class: 'btn primary', id: 'save', onclick: save }, 'Save tabs'))),
    el('div', { id: 'list' }));
}
function update() {
  const n = DATA.tabs_open;
  $('info').textContent = n
    ? 'Save the ' + n + ' open tab' + (n === 1 ? '' : 's') + ' so you can bring them back later. Restored tabs stay asleep until you click them, so they use no memory.'
    : 'Open some web pages first, then come back to save them.';
  $('save').disabled = !n;
  const rows = DATA.sets.map((s) =>
    el('div', { class: 'row' },
      el('div', { class: 'main' },
        el('span', { class: 'name' }, s.name),
        el('div', { class: 'sub' }, s.tabs.length + ' tab' + (s.tabs.length === 1 ? '' : 's') + ' · saved ' + fmtFull(s.saved)),
        el('details', {}, el('summary', {}, 'Show tabs'),
          el('ul', {}, ...s.tabs.map((t) => el('li', {}, (t.title || host(t.url)) + ' — ' + host(t.url)))))),
      el('button', { class: 'btn', title: 'Open these tabs next to your current ones', onclick: () => send({ cmd: 'set_open', id: s.id, replace: false }) }, 'Open'),
      el('button', { class: 'btn', title: 'Close your current tabs and open these', onclick: () => send({ cmd: 'set_open', id: s.id, replace: true }) }, 'Replace tabs'),
      twoStep(el('button', { class: 'btn ghost danger' }, 'Delete'), () => send({ cmd: 'set_delete', id: s.id }))));
  $('list').replaceChildren(...(rows.length ? rows : [el('p', { class: 'empty' }, 'No saved tab sets yet.')]));
}
"#;

const SETTINGS_JS: &str = r#"
// Read the chosen picture, shrink it (so the new-tab page stays fast), hand it to Rust.
function importFile(e) {
  const f = e.target.files && e.target.files[0];
  e.target.value = '';
  if (!f) return;
  const r = new FileReader();
  r.onload = () => {
    const text = String(r.result);
    if (text.trimStart().startsWith('{')) { send({ cmd: 'import_backup', text }); return; }
    // A bookmarks file from another browser: read it as a document (nothing in it runs).
    const doc = new DOMParser().parseFromString(text, 'text/html');
    const items = [...doc.querySelectorAll('a[href]')]
      .map((a) => ({ title: a.textContent.trim().slice(0, 300), url: a.getAttribute('href') }))
      .filter((b) => /^https?:\/\//i.test(b.url)).slice(0, 10000);
    send({ cmd: 'import_bookmarks', items });
  };
  r.readAsText(f);
}
function pickPhoto(e) {
  const file = e.target.files && e.target.files[0];
  e.target.value = '';
  if (!file) return;
  const reader = new FileReader();
  reader.onload = () => {
    const img = new Image();
    img.onload = () => {
      const scale = Math.min(1, 1920 / img.width, 1200 / img.height);
      const c = document.createElement('canvas');
      c.width = Math.max(1, Math.round(img.width * scale));
      c.height = Math.max(1, Math.round(img.height * scale));
      c.getContext('2d').drawImage(img, 0, 0, c.width, c.height);
      send({ cmd: 'set_background', data: c.toDataURL('image/jpeg', 0.82) });
    };
    img.onerror = () => { $('photoNote').textContent = 'That file could not be read as a picture.'; };
    img.src = reader.result;
  };
  reader.readAsDataURL(file);
}
function build() {
  const custom = el('input', { class: 'text', id: 'custom', placeholder: 'https://example.com/search?q=%s' });
  const saveCustom = () => {
    const v = custom.value.trim();
    const ok = /^https?:\/\/\S+$/.test(v) && v.includes('%s');
    $('err').textContent = ok ? '' : 'The address must start with http:// or https:// and contain %s where your search words go.';
    if (ok) send({ cmd: 'set_custom_search', url: v });
  };
  custom.addEventListener('keydown', (e) => { if (e.key === 'Enter') saveCustom(); });
  $('app').append(
    el('h2', {}, 'Search engine'),
    el('div', { class: 'card' },
      el('div', { id: 'engines' }),
      el('div', { class: 'choice' },
        el('input', { type: 'radio', name: 'engine', id: 'customRadio', onchange: saveCustom }),
        el('span', {}, 'Custom'), custom, el('button', { class: 'btn', onclick: saveCustom }, 'Use')),
      el('div', { class: 'err', id: 'err' }),
      el('p', { class: 'note' }, 'Used when you type words in the address bar, and for the Home button.')),
    el('h2', {}, 'Appearance'),
    el('div', { class: 'card' },
      el('div', { id: 'themes' }),
      el('div', { class: 'swatches', id: 'swatches' }),
      el('p', { class: 'note' }, 'Accent colour is used for links, buttons and highlights.')),
    el('h2', {}, 'New-tab photo'),
    el('div', { class: 'card' },
      el('div', { class: 'bar', style: 'margin:0;flex-wrap:wrap;gap:10px' },
        el('button', { class: 'btn primary', onclick: () => $('photo').click() }, 'Choose photo…'),
        el('button', { class: 'btn ghost', id: 'photoClear', onclick: () => send({ cmd: 'clear_background' }) }, 'Remove photo'),
        el('input', { id: 'photo', type: 'file', accept: 'image/*', style: 'display:none', onchange: pickPhoto })),
      el('p', { class: 'note', id: 'photoNote' }, '')),
    el('h2', {}, 'Privacy'),
    el('div', { class: 'card' },
      el('div', { id: 'privacy' }),
      el('p', { class: 'note' }, 'Changing these reloads your open pages.')),
    el('h2', {}, 'Ad and tracker blocker'),
    el('div', { class: 'card' },
      el('div', { class: 'bar', style: 'margin:0' },
        el('div', { id: 'blk', style: 'flex:1' }),
        el('button', { class: 'btn', onclick: () => send({ cmd: 'toggle_blocker' }) }, 'Turn on / off')),
      el('p', { class: 'note' }, 'Turning it on or off reloads your open pages.'),
      el('div', { id: 'sites' })),
    el('h2', {}, 'When Lite Browser starts'),
    el('div', { class: 'card' },
      el('div', { id: 'startup' }),
      el('div', { class: 'choice' }, el('span', {}, 'Address'),
        el('input', { class: 'text', id: 'startupUrl', placeholder: 'https://example.com', style: 'flex:1' }),
        el('button', { class: 'btn', onclick: () => send({ cmd: 'set_startup', mode: 'url', url: $('startupUrl').value }) }, 'Use this page'))),
    el('h2', {}, 'Search shortcuts'),
    el('div', { class: 'card' },
      el('p', { class: 'note', style: 'margin:0 0 8px' }, 'Type a shortcut, a space, then your words in the address bar. Example: yt lo-fi beats'),
      el('div', { id: 'shortcuts', class: 'chips' })),
    el('h2', {}, 'Backup and import'),
    el('div', { class: 'card' },
      el('div', { class: 'bar', style: 'margin:0;flex-wrap:wrap;gap:10px' },
        el('button', { class: 'btn', onclick: () => send({ cmd: 'export_backup' }) }, 'Export backup'),
        el('button', { class: 'btn', onclick: () => $('importFile').click() }, 'Import backup or bookmarks…'),
        el('input', { id: 'importFile', type: 'file', accept: '.json,.html,.htm', style: 'display:none', onchange: importFile })),
      el('p', { class: 'note' }, 'A backup holds your bookmarks, saved tabs and settings in one file, saved to Downloads. You can also import the bookmarks file that Chrome, Edge or Firefox exports (.html).'),
      el('p', { class: 'note', id: 'importNote' }, '')),
    el('h2', {}, 'Default browser'),
    el('div', { class: 'card' },
      el('button', { class: 'btn', onclick: () => send({ cmd: 'open_default_apps' }) }, 'Choose default browser…'),
      el('p', { class: 'note' }, 'Opens Windows settings. Pick Lite Browser there to open links from other apps in it.')),
    el('h2', {}, 'Clear data'),
    el('div', { class: 'card' },
      el('div', { class: 'bar', style: 'margin:0;flex-wrap:wrap' },
        twoStep(el('button', { class: 'btn danger' }, 'Clear history'), () => send({ cmd: 'history_clear' })),
        twoStep(el('button', { class: 'btn danger' }, 'Clear cookies, logins and cache'), () => send({ cmd: 'clear_site_data' }))),
      el('p', { class: 'note' }, 'Clearing cookies signs you out of websites. Bookmarks and downloads are kept.')),
    el('h2', {}, 'About'),
    el('div', { class: 'card' },
      el('div', { id: 'about' }),
      el('p', { class: 'note' }, 'Free software under the MIT licence. Project page: https://github.com/jenkinasmantvydas-sudo/lite-browser')),
    el('h2', {}, 'Your data'),
    el('div', { class: 'card' },
      el('div', { id: 'dir' }),
      el('p', { class: 'note' }, 'Add your own blocked domains to blocklist.txt in that folder. Bookmarks, history and saved tabs are stored there too.')));
}
function update() {
  const box = $('engines');
  box.replaceChildren(...DATA.engines.map((e) =>
    el('label', { class: 'choice' },
      el('input', { type: 'radio', name: 'engine', value: e.key, checked: DATA.engine === e.key ? 'checked' : null, onchange: () => send({ cmd: 'set_engine', key: e.key }) }),
      el('span', {}, e.name))));
  for (const r of box.querySelectorAll('input')) r.checked = DATA.engine === r.value;
  $('customRadio').checked = DATA.engine === 'custom';
  if (document.activeElement !== $('custom')) $('custom').value = DATA.custom;
  $('startup').replaceChildren(...[['last', 'Open the tabs I had last time'], ['newtab', 'Open a new tab page'], ['url', 'Open a specific page']].map(([k, name]) =>
    el('label', { class: 'choice' },
      el('input', { type: 'radio', name: 'startup', checked: DATA.startup === k ? 'checked' : null,
        onchange: () => { if (k === 'url') { $('startupUrl').focus(); } else send({ cmd: 'set_startup', mode: k, url: '' }); } }),
      el('span', {}, name))));
  if (document.activeElement !== $('startupUrl')) $('startupUrl').value = DATA.startup_url;
  $('shortcuts').replaceChildren(...DATA.shortcuts.map((s) => el('span', { class: 'chip' }, el('code', {}, s.key), s.name)));
  $('importNote').textContent = DATA.import_note;
  $('about').textContent = 'Lite Browser ' + DATA.version + ' by ' + DATA.author + '. Copyright (c) 2026.';
  $('photoNote').textContent = DATA.has_background ? 'Your photo is shown on the new-tab page. It is stored only on this computer.' : 'No photo chosen. Pick any picture; it is shrunk and kept on this computer.';
  $('photoClear').style.display = DATA.has_background ? '' : 'none';
  $('blk').textContent = DATA.blocker ? 'Blocker is ON' : 'Blocker is OFF';
  $('themes').replaceChildren(...[['dark', 'Dark'], ['midnight', 'Midnight (pure black)'], ['ocean', 'Ocean'], ['forest', 'Forest'], ['light', 'Light'], ['system', 'Same as my computer']].map(([k, name]) =>
    el('label', { class: 'choice' },
      el('input', { type: 'radio', name: 'theme', checked: DATA.theme === k ? 'checked' : null, onchange: () => send({ cmd: 'set_theme', value: k }) }),
      el('span', {}, name))));
  $('swatches').replaceChildren(...DATA.accents.map((a) =>
    el('button', { class: 'swatch' + (DATA.accent === a.key ? ' on' : ''), title: a.key, style: 'background:' + a.dark, onclick: () => send({ cmd: 'set_accent', value: a.key }) })));
  const toggle = (key, label, note) => el('label', { class: 'toggle' },
    el('input', { type: 'checkbox', checked: DATA[key] ? 'checked' : null, onchange: (e) => send({ cmd: 'set_privacy', key, on: e.target.checked }) }),
    el('span', {}, label, el('div', { class: 'sub' }, note)));
  $('privacy').replaceChildren(
    toggle('strip_tracking', 'Remove tracking from links', 'Strips utm_*, fbclid, gclid and similar from addresses you open.'),
    toggle('https_upgrade', 'Open http:// links as https://', 'Turn this off if a site only works without HTTPS. Local addresses are never changed.'));
  $('sites').replaceChildren(...(DATA.shield_off.length ? [
    el('p', { class: 'note' }, 'Sites where the blocker is switched off:'),
    el('div', { class: 'chips' }, ...DATA.shield_off.map((h) =>
      el('span', { class: 'chip' }, h, el('button', { class: 'btn ghost', style: 'padding:2px 8px', title: 'Turn the blocker back on for this site', onclick: () => send({ cmd: 'shield_remove', host: h }) }, '×'))))] : []));
  $('dir').textContent = DATA.dir;
}
"#;
