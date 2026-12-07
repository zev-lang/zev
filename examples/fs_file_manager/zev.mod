module examples.fs_file_manager

package {
    name: "fs_file_manager",
    version: "0.1.0",
}

artifacts {
    bin "fs_file_manager" {
        entry: "src/main.zev",
        opt: debug,
    },
}
