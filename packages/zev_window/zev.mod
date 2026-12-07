module zev_window

package {
    name: "zev_window",
    version: "0.1.0",
    description: "First-party native windowing and 2D drawing package for Zev",
    license: "MIT",
}

targets {
    default: native,
}

artifacts {
    lib "zev_window" {
        entry: "src/lib.zev",
        kind: static,
        opt: debug,
    },
}

dependencies {
    "X11": { system: "X11", header: "X11/Xlib.h" },
}
