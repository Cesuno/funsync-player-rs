{ pkgs ? import <nixpkgs> {} }:

let
  runtimeLibs = with pkgs; [
    libGL
    libxkbcommon
    wayland
    libx11
    libXcursor
    libXrandr
    libXi
    fontconfig
    mpv
  ];
in
pkgs.mkShell {
  buildInputs = with pkgs; [
    cargo
    rustc
    clippy
    rustfmt
    pkg-config
    mpv
    ffmpeg
  ] ++ runtimeLibs;

  LD_LIBRARY_PATH = "${pkgs.lib.makeLibraryPath runtimeLibs}:/run/opengl-driver/lib";

  shellHook = ''
    echo "⚡ FunSync Player development shell ready!"
    echo "   Rust: $(rustc --version)"
    echo "   Cargo: $(cargo --version)"
    echo "   MPV: $(mpv --version | head -n 1)"
  '';
}
