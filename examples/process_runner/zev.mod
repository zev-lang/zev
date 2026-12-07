module examples.process_runner

package {
    name: "process_runner",
    version: "0.1.0",
}

artifacts {
    bin "process_runner" {
        entry: "src/main.zev",
        opt: debug,
    },
}
