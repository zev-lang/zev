module examples.gui_window

package {
    name: "gui_window",
    version: "0.1.0",
}

artifacts {
    bin "gui_window" {
        entry: "src/main.zev",
        opt: debug,
    },
}

targets {
    default: native,
}

dependencies {
    "zev_window": { path: "../../packages/zev_window" },
}
