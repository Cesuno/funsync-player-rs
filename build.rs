use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_ffmpeg_c_api)");
    println!("cargo:rerun-if-changed=src/ffmpeg_thumb.c");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let pkg = Command::new("pkg-config")
        .args([
            "--cflags",
            "--libs",
            "libavformat",
            "libavcodec",
            "libswscale",
            "libavutil",
        ])
        .output();

    let Ok(output) = pkg else {
        println!("cargo:warning=pkg-config not available; using ffmpeg CLI fallback for thumbnails");
        return;
    };
    if !output.status.success() {
        println!(
            "cargo:warning=FFmpeg C dev libraries not found via pkg-config; using ffmpeg CLI fallback"
        );
        return;
    }

    let flags = String::from_utf8_lossy(&output.stdout);
    let mut cflags: Vec<String> = Vec::new();
    let mut link_search: Vec<String> = Vec::new();
    let mut link_libs: Vec<String> = Vec::new();

    for token in flags.split_whitespace() {
        if token.starts_with("-I") || token.starts_with("-D") {
            cflags.push(token.to_string());
        } else if let Some(dir) = token.strip_prefix("-L") {
            link_search.push(dir.to_string());
        } else if let Some(lib) = token.strip_prefix("-l") {
            link_libs.push(lib.to_string());
        }
    }

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let obj_path = out_dir.join("ffmpeg_thumb.o");
    let lib_path = out_dir.join("libffmpeg_thumb.a");

    let mut cc_cmd = Command::new(&cc);
    cc_cmd
        .args(["-O3", "-fPIC", "-std=c99", "-Wall", "-Wextra", "-c"])
        .args(&cflags)
        .arg("src/ffmpeg_thumb.c")
        .arg("-o")
        .arg(&obj_path);

    let cc_status = cc_cmd.status();
    if !matches!(cc_status, Ok(s) if s.success()) {
        println!("cargo:warning=Failed to compile src/ffmpeg_thumb.c; using ffmpeg CLI fallback");
        return;
    }

    let ar = env::var("AR").unwrap_or_else(|_| "ar".to_string());
    let ar_status = Command::new(&ar)
        .arg("rcs")
        .arg(&lib_path)
        .arg(&obj_path)
        .status();
    if !matches!(ar_status, Ok(s) if s.success()) {
        println!("cargo:warning=Failed to archive libffmpeg_thumb.a; using ffmpeg CLI fallback");
        return;
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=ffmpeg_thumb");
    for dir in link_search {
        println!("cargo:rustc-link-search=native={dir}");
    }
    for lib in link_libs {
        println!("cargo:rustc-link-lib={lib}");
    }
    println!("cargo:rustc-cfg=has_ffmpeg_c_api");
}
