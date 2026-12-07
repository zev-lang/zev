# `zev_webview`

First-party native WebView package for Zev (backed by WebKitGTK 4.1 + GTK 3 on Linux).

## System Requirements (Linux)
```bash
# Ubuntu / Debian
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev
```

## Usage

In your project's `zev.mod`:
```zev
dependencies {
    "zev_webview": { path: "../../packages/zev_webview" },
}
```
