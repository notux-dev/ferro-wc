# WRITTEN BY AI, BUT FOR ME, SHARED FOR EVERYONE
# ferro-wc

A floating Wayland compositor written in Rust on [Smithay](https://github.com/Smithay/smithay)
(not wlroots). It is meant for people who like cwm, fvwm and dwl: small, hackable, and
configured by editing a source file and rebuilding (suckless style).
 
What makes it different:
 
- **Infinity canvas** – zoom, pan, overview, and a camera that can lock onto a window.
- **Free window rotation** – turn any window to any angle about its centre, or turn the
  whole view. Input follows the rotation.
- **Soup physics** – windows drift, bounce, and can be thrown.
- **Halo** – a thick black outline around every window; touching windows share one halo.
  Grab the halo to move the whole cluster.
- **Gummy windows, routes and orbits** – wobbling windows, figure-eight flights, orbiting.
- **Gather** – pull every window to the focused one and pack them tidily; press again to
  send everything back.
- No title bars, black borders, wlr-layer-shell (wallpaper, bars, launchers), screenshots.
Status: pre-1.0. See [ROADMAP.md](ROADMAP.md) and [CHANGELOG.md](CHANGELOG.md).
Licensed under GPL-3.0-only.
 
## Requirements
 
Rust (stable, edition 2021), `pkg-config`, and these system libraries:
 
| Needed for | Package (nixpkgs name) |
|---|---|
| Wayland protocol | `wayland` |
| Keyboard layouts | `libxkbcommon` |
| Input devices | `libinput` |
| Seat / session (TTY mode) | `seatd` (or systemd-logind) |
| GPU buffers | `libgbm`, `libdrm` |
| OpenGL ES / EGL | `libglvnd` |
| Device discovery | `udev` |
 
Programs started by the default config (all optional, change them in `src/config.rs`):
 
| Program | Role |
|---|---|
| `foot` | terminal |
| `wofi` | application launcher |
| `swaybg` | wallpaper (`~/wall/wall.png`) |
| `waybar` | status bar |
 
## Build on NixOS (recommended)
 
`shell.nix` in the repository root provides everything above, plus the runtime libraries
and programs:
 
```nix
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
```
 
```sh
git clone <this repository> ferro-wc
cd ferro-wc
nix-shell                  # enter the build environment
cargo build --release      # binary: target/release/ferro-wc
```
 
Build inside `nix-shell`; outside it the linker will not find `libxkbcommon` and friends.
 
## Build on other distributions
 
Install the development packages for the libraries listed above, then:
 
```sh
cargo build --release
```
 
Debian/Ubuntu example:
`sudo apt install libwayland-dev libxkbcommon-dev libinput-dev libseat-dev libgbm-dev libdrm-dev libegl-dev libudev-dev pkg-config`
 
## Install the rice (optional)
 
Example configs for wofi and waybar live in `rice/`:
 
```sh
mkdir -p ~/.config/wofi ~/.config/waybar ~/wall
cp rice/wofi/*   ~/.config/wofi/
cp rice/waybar/* ~/.config/waybar/
cp /path/to/picture.png ~/wall/wall.png
```
 
The waybar config is a floating bar at the bottom of the screen with an 8 px gap from the
edges. For foot, use your own `~/.config/foot/foot.ini`.
 
## Run
 
```sh
ferro-wc --winit     # nested in a window under X11 or another Wayland session (to try it)
ferro-wc --tty       # on bare hardware, from a text console (needs seatd or logind)
ferro-wc             # picks automatically: nested if a display is already running
ferro-wc -c <cmd>    # run a command once the compositor is up
```
 
On NixOS from a TTY, enable a seat manager, for example `services.seatd.enable = true;`
and add your user to the `seat` group (or rely on logind). Switch virtual terminals with
Ctrl+Alt+F1..F12.
 
Start programs with Alt+Shift+Enter (terminal) or Alt+P (launcher), or from a terminal
with `WAYLAND_DISPLAY=wayland-1 <program>`. The programs in `AUTOSTART` (wallpaper, bar,
terminal) start automatically.
 
## Keys (defaults)
 
`Alt` is the window modifier (`MODKEY`), `Win` is the camera modifier (`CANVAS_MOD`),
`Win+Alt` acts on a whole cluster. All of this lives in `src/config.rs`.
 
### Windows and programs
 
| Keys | Action |
|---|---|
| Alt+Shift+Enter | open terminal |
| Alt+P | launcher |
| Alt+Shift+C | close window |
| Alt+Shift+Q | quit ferro-wc |
| Alt+J / Alt+K, Alt+Tab / Alt+Shift+Tab | focus next / previous |
| Alt+F | maximize toggle |
| Alt+1 … 9 | go to group 1 … 9 |
| Alt+Shift+1 … 9 | send window to group |
| Alt+left-drag | move window |
| Alt+right-drag | resize window |
| Alt+left-drag on a halo | move the whole cluster |
| Print | screenshot to `~/Pictures` |
| Win+Space or Alt+Shift (alone) | switch keyboard layout (English / Russian) |
 
### Camera (infinity canvas)
 
| Keys | Action |
|---|---|
| Win+wheel | zoom around the cursor |
| Win+= / Win+- | zoom in / out |
| Win+left-drag | pan the canvas |
| Win+arrows | pan by keyboard |
| Win+A | overview of every window (again: go back) |
| Win+F | fit the focused window |
| Win+L | lock the camera onto the focused window |
| Win+0 | reset view (100 %, origin) |
 
### Rotation
 
| Keys | Action |
|---|---|
| Alt+[ / Alt+] | turn the focused window by 5° |
| Alt+Ctrl+wheel | turn the focused window with the wheel |
| Alt+middle-drag | turn a window to any angle (snaps near 0°/90°/180°/270°) |
| Alt+Ctrl+0 | reset the window's angle |
| Win+[ / Win+] | turn the whole view (every window) |
| Win+Ctrl+wheel | turn the whole view with the wheel |
| Win+Ctrl+0 | reset the view's angle |
 
With the camera locked onto a window (Win+L), turning that window turns the world the
other way, so the window stays upright on screen; when you release the lock the camera
swings back and the window keeps its angle.
 
### Effects
 
| Keys | Action |
|---|---|
| Alt+S | toggle soup physics |
| Alt+Shift+S | shake: kick every unfocused window |
| Alt+G / Win+Alt+G | gummy window / gummy cluster |
| Alt+R / Win+Alt+R | fly along a figure eight (window / cluster) |
| Alt+O | orbit: click a window, the focused one circles it |
| Alt+Shift+O | figure eight that follows a clicked window |
| Alt+C | gather every window around the focused one and pack them; press again to return |
 
Gather lines turned windows up to the nearest quarter turn (horizontal or vertical) so
the packing stays clean.
 
## Configuration
 
Everything is in `src/config.rs`: modifiers, key bindings, programs (`TERMINAL`,
`LAUNCHER`, `WALLPAPER`, `BAR`, `AUTOSTART`), border and halo look, physics constants,
rotation step (`ROTATE_STEP_DEG`) and snapping (`ROTATE_SNAP_DEG`), keyboard layouts
(`XKB_LAYOUT`, `XKB_OPTIONS`). Edit it and run `cargo build --release` again.
 
Set `XKB_LAYOUT = ""` and `XKB_OPTIONS = ""` to use a single system layout.
 
## Troubleshooting
 
- `cannot find -lxkbcommon` (or similar) – build inside `nix-shell`.
- `failed to spawn foot` – the program is not in `PATH`; run from `nix-shell` or change
  `TERMINAL` in `src/config.rs`.
- Black screen in TTY mode – check that seatd or logind is running and that you are in the
  right group; try `--winit` first to rule out configuration problems.
- Windows from some clients (GPU/dmabuf) may look mirrored when rotated – a known issue,
  see the roadmap.
## Contributing
 
Issues and pull requests are welcome. The code is organised by feature (`physics.rs`,
`rotate.rs`, `canvas.rs`, `halo.rs`, `gather.rs`, `route.rs`, `render.rs`, `input.rs`);
`cargo test` runs the unit tests.
