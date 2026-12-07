module examples.json_config

package {
    name: "json_config",
    version: "0.1.0",
}

artifacts {
    bin "json_config" {
        entry: "src/main.zev",
        opt: debug,
    },
}
