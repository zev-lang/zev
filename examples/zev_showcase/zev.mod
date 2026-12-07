module examples.zev_showcase

package {
    name: "zev_showcase",
    version: "0.1.0",
}

artifacts {
    bin "zev_showcase" {
        entry: "src/main.zev",
        opt: debug,
    },
}
