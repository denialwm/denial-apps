//! Compiles the narrow FFmpeg and PipeWire adapters; the policy stays in Rust.

fn main() {
    let mut build = cc::Build::new();
    let mut libraries = Vec::new();
    // libdrm is only its header, for the names of the pixel formats.
    for library in [
        "libavformat",
        "libavcodec",
        "libavutil",
        "libswscale",
        "libswresample",
        "libpipewire-0.3",
        "libdrm",
    ] {
        let found = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe(library)
            .unwrap_or_else(|error| panic!("{library} development files are required: {error}"));
        build.includes(&found.include_paths);
        if library != "libdrm" {
            libraries.push(found);
        }
    }
    build
        .files(["src/video/media.c", "src/video/audio.c"])
        .flag("-std=c11")
        .flag("-D_GNU_SOURCE")
        // Callbacks have fixed signatures.
        .flag("-Wno-unused-parameter")
        // PipeWire's own headers.
        .flag("-Wno-missing-field-initializers")
        .warnings(true)
        .compile("gallery_video");
    // After the adapters: the linker drops a library nothing before it needs.
    for library in libraries {
        for path in library.link_paths {
            println!("cargo:rustc-link-search=native={}", path.display());
        }
        for name in library.libs {
            println!("cargo:rustc-link-lib={name}");
        }
    }
    for file in ["src/video/media.c", "src/video/audio.c"] {
        println!("cargo:rerun-if-changed={file}");
    }
}
