module zev_gfx

package {
    name: "zev_gfx",
    version: "0.1.0",
    description: "First-party GPU-backed 2D framebuffer and shader package for Zev",
    license: "MIT",
}

targets {
    default: native,
}

artifacts {
    lib "zev_gfx" {
        entry: "src/lib.zev",
        kind: static,
        opt: speed,
    },
}
