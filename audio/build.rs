fn main() {
    let root = std::path::Path::new("../artifacts/rnnoise");
    assert!(
        root.join("src/rnnoise_data.c").exists(),
        "Run ./Build-RNNoise.ps1 -PrepareOnly first"
    );
    let mut c = cc::Build::new();
    c.include(root.join("include"))
        .include(root.join("src"))
        .include("include")
        .define("RNNOISE_BUILD", None)
        .define("DISABLE_DEBUG_FLOAT", None)
        .opt_level(2)
        .warnings(false);
    if c.get_compiler().is_like_msvc() {
        c.flag("/std:c11")
            .define("_USE_MATH_DEFINES", None)
            .define("_CRT_SECURE_NO_WARNINGS", None)
            .define("WIN32", None)
            .define("OPUS_X86_MAY_HAVE_SSE2", None);
    }
    for file in [
        "denoise",
        "rnn",
        "pitch",
        "kiss_fft",
        "celt_lpc",
        "nnet",
        "nnet_default",
        "parse_lpcnet_weights",
        "rnnoise_data",
        "rnnoise_tables",
    ] {
        c.file(root.join(format!("src/{file}.c")));
    }
    println!("cargo:rerun-if-changed=../artifacts/rnnoise/src");
    println!("cargo:rerun-if-changed=../artifacts/rnnoise/include");
    println!("cargo:rerun-if-changed=include");
    c.compile("zvonilka_rnnoise");
}
