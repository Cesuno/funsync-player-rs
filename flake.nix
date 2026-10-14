{
  description = "High-Performance Funscript Video Player with Lovense Edge 2 & Gush 2 Sync";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
        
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
      {
        devShells.default = pkgs.mkShell {
          buildInputs = with pkgs; [
            cargo
            rustc
            pkg-config
            mpv
            ffmpeg
          ] ++ runtimeLibs;

          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath runtimeLibs;

          shellHook = ''
            echo "⚡ FunSync Player development shell ready!"
            echo "   Rust: $(rustc --version)"
            echo "   Cargo: $(cargo --version)"
            echo "   MPV: $(mpv --version | head -n 1)"
          '';
        };
      }
    );
}
