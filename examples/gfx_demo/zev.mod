module gfx_demo

package {
    name: "gfx_demo",
    version: "0.1.0",
    description: "Example GPU-backed 2D framebuffer app using zev_gfx",
    license: "MIT",
}

targets {
    default: native,
}

dependencies {
    "zev_gfx": { path: "../../packages/zev_gfx" },
    "zev_window": { path: "../../packages/zev_window" },
}
