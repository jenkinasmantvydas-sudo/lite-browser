# Lite Browser

A small, fast, lightweight desktop browser written in Rust (`tao` + `wry`, using the
system webview: WebView2 on Windows). Created by **jenkinasmantvydas-sudo**.

## Features
Tabs with automatic sleep (very low memory), pinned tabs, drag to reorder, tab right-click menu,
private tabs, bookmarks, history, downloads, find in page, reader mode, per-site zoom,
ad and tracker blocker (with per-site switch), tracking-parameter removal, HTTPS upgrade,
address suggestions, search shortcuts (`yt cats`, `w rust`, ...), themes and accent colours,
new-tab page with your own background photo, saved tab sets, backup and import
(including bookmarks from Chrome, Edge and Firefox).

## Build (Windows)
Push to GitHub: the workflow in `.github/workflows/build-windows.yml` builds
`lite-browser-setup.exe` and uploads it as an artifact.
Or locally: install Rust, then `cargo build --release`.

## Licence
MIT, see `LICENSE`. You may use and modify this project, but the copyright notice must stay.
