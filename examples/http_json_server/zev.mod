module examples.http_json_server

package {
    name: "http_json_server",
    version: "0.1.0",
}

artifacts {
    bin "http_json_server" {
        entry: "src/main.zev",
        opt: debug,
    },
}
