module examples.hello_errors

package {
    name: "hello_errors",
    version: "0.1.0",
}

artifacts {
    bin "hello_errors" {
        entry: "src/main.zev",
        opt: debug,
    },
}
