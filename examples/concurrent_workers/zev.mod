module examples.concurrent_workers

package {
    name: "concurrent_workers",
    version: "0.1.0",
}

artifacts {
    bin "concurrent_workers" {
        entry: "src/main.zev",
        opt: debug,
    },
}
