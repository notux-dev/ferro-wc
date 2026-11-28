//! wlr-layer-shell (wallpapers such as swaybg, bars) and server-side decorations.
//! Layer surfaces are only drawn; they do not take pointer or keyboard focus yet.

use smithay::{
    delegate_layer_shell, delegate_xdg_decoration,
    desktop::{layer_map_for_output, LayerSurface as DesktopLayerSurface},
    output::Output,
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
        wayland_server::protocol::wl_output::WlOutput,
    },
    wayland::shell::{
        wlr_layer::{Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        xdg::{
            decoration::XdgDecorationHandler,
            ToplevelSurface,
        },
    },
};

use crate::Ferro;

impl WlrLayerShellHandler for Ferro {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        wl_output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let output = wl_output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.space.outputs().next().cloned());
        let Some(output) = output else { return };
        let mut map = layer_map_for_output(&output);
        let _ = map.map_layer(&DesktopLayerSurface::new(surface, namespace));
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in outputs {
            let mut map = layer_map_for_output(&output);
            let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        if self.layer_kb.as_ref() == Some(surface.wl_surface()) {
            self.layer_kb = None;
            self.focus_topmost();
        }
    }
}

delegate_layer_shell!(Ferro);

// Windows never get title bars from us: ask every client to leave them out.
impl XdgDecorationHandler for Ferro {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: Mode) {
        server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        server_side(&toplevel);
    }
}

fn server_side(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|s| s.decoration_mode = Some(Mode::ServerSide));
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

delegate_xdg_decoration!(Ferro);
