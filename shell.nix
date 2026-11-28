{ pkgs ? import <nixpkgs> {} }:
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ cargo rustc pkg-config ];
  buildInputs = with pkgs; [
    wayland libxkbcommon libinput seatd libgbm libdrm libglvnd udev
    foot wofi swaybg waybar
  ];
  # needed to *run* ferro-wc from the dev shell (EGL/GL/Wayland/X11 for --winit)
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [
    wayland libxkbcommon libglvnd libGL libinput seatd libgbm libdrm udev
    xorg.libX11 xorg.libXcursor xorg.libXi xorg.libXrandr
  ]);
}
