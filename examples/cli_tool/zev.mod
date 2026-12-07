module examples.cli_tool

package {
    name: "cli_tool",
    version: "0.1.0",
}

artifacts {
    bin "cli_tool" {
        entry: "src/main.zev",
        opt: debug,
    },
}
