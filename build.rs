use std::env;

fn main() {
    println!("cargo:rerun-if-changed=cpp/kv_engine.h");
    println!("cargo:rerun-if-changed=cpp/kv_engine.cpp");

    let mut build = cc::Build::new();
    build.cpp(true).include("cpp").file("cpp/kv_engine.cpp");

    let compiler = build.get_compiler();
    if compiler.is_like_msvc() {
        build
            .flag_if_supported("/std:c++17")
            .flag("/EHsc")
            .flag("/W4");
    } else {
        build
            .flag("-std=c++17")
            .flag("-Wall")
            .flag("-Wextra")
            .flag("-O3");
    }

    // Allow overriding compiler via CXX env var seamlessly across Linux, macOS, and Windows.
    if let Ok(cxx) = env::var("CXX") {
        println!("cargo:warning=Using custom CXX compiler: {cxx}");
    }

    build.compile("kv_engine_cpp");
}
