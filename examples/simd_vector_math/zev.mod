module examples.simd_vector_math

package {
    name: "simd_vector_math",
    version: "0.1.0",
}

artifacts {
    bin "simd_vector_math" {
        entry: "src/main.zev",
        opt: debug,
    },
}
