module examples.region_arena

package {
    name: "region_arena",
    version: "0.1.0",
}

artifacts {
    bin "region_arena" {
        entry: "src/main.zev",
        opt: debug,
    },
}
