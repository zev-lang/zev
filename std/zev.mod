module std

package {
    name: "std",
    version: "0.0.0",
    description: "Zev Standard Library",
    license: "MIT",
}

artifacts {
    test "std_tests" {
        dir: "src",
        opt: debug,
    },
}
