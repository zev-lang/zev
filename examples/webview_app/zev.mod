module webview_app

package {
    name: "webview_app",
    version: "0.1.0",
    description: "Example desktop WebView app using zev_webview",
    license: "MIT",
}

targets {
    default: native,
}

dependencies {
    "zev_webview": { path: "../../packages/zev_webview" },
}
