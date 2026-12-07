module examples.http_request_parser

package {
    name: "http_request_parser",
    version: "0.1.0",
}

artifacts {
    bin "http_request_parser" {
        entry: "src/main.zev",
        opt: debug,
    },
}
