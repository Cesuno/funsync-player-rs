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
          libepoxy
          libxkbcommon
          wayland
          libx11
          libXcursor
          libXrandr
          libXi
          fontconfig
          mpv
          gtk4
          libadwaita
          glib
          pango
          cairo
          gdk-pixbuf
          graphene
          librsvg
        ];
      in
      {
        devShells.default = pkgs.mkShell {
          buildInputs = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            pkg-config
            mpv
            ffmpeg
            xorg-server
            openbox
            xdotool
            mesa
            gsettings-desktop-schemas
            adwaita-icon-theme
            hicolor-icon-theme
            shared-mime-info
          ] ++ runtimeLibs;

          LD_LIBRARY_PATH = "${pkgs.lib.makeLibraryPath runtimeLibs}:/run/opengl-driver/lib";

          shellHook = ''
            export XDG_DATA_DIRS="${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.gtk4}/share/gsettings-schemas/${pkgs.gtk4.name}:${pkgs.adwaita-icon-theme}/share:${pkgs.hicolor-icon-theme}/share:${pkgs.shared-mime-info}/share:''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
            if [ -d "${pkgs.librsvg}/lib/gdk-pixbuf-2.0/2.10.0/loaders" ]; then
              export GDK_PIXBUF_MODULEDIR="${pkgs.librsvg}/lib/gdk-pixbuf-2.0/2.10.0/loaders"
            fi
            if [ -d "/run/opengl-driver/share/egl/egl_external_platform.d" ]; then
              case ":''${__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS:-}:" in
                *":/run/opengl-driver/share/egl/egl_external_platform.d:"*) ;;
                *)
                  export __EGL_EXTERNAL_PLATFORM_CONFIG_DIRS="/run/opengl-driver/share/egl/egl_external_platform.d''${__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS:+:$__EGL_EXTERNAL_PLATFORM_CONFIG_DIRS}"
                  ;;
              esac
            fi
            echo "⚡ FunSync Player development shell ready!"
            echo "   Rust: $(rustc --version)"
            echo "   Cargo: $(cargo --version)"
            echo "   MPV: $(mpv --version | head -n 1)"
          '';
        };
      }
    );
}
