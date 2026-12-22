# What gpui links, and what it loads when it runs.
{ pkgs }:
rec {
  libraries = with pkgs; [
    fontconfig
    freetype
    libxkbcommon
    wayland
  ];
  # Opened by name, so nothing records where they are.
  loaded = with pkgs; [
    vulkan-loader
    wayland
  ];
}
