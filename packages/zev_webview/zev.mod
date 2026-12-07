module zev_webview

package {
    name: "zev_webview",
    version: "0.1.0",
    description: "First-party native WebView package for Zev (WebKitGTK on Linux)",
    license: "MIT",
}

targets {
    default: native,
}

artifacts {
    lib "zev_webview" {
        entry: "src/lib.zev",
        kind: static,
        opt: debug,
    },
}

dependencies {
    "webkit2gtk-4.1": { system: "webkit2gtk-4.1" },
    "gtk-3": { system: "gtk-3" },
    "gobject-2.0": { system: "gobject-2.0" },
}
