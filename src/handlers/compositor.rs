use crate::{grabs::resize_grab, state::ClientState, Ferro};
use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    desktop::{layer_map_for_output, WindowSurfaceType},
    wayland::shell::wlr_layer::{KeyboardInteractivity, Layer, LayerSurfaceData},
    delegate_compositor, delegate_shm,
    reexports::wayland_server::{
        protocol::{wl_buffer, wl_surface::WlSurface},
        Client,
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{
            get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use super::xdg_shell;

impl CompositorHandler for Ferro {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self
                .space
                .elements()
                .find(|w| w.toplevel().unwrap().wl_surface() == &root)
            {
                window.on_commit();
            }
        };

        // layer surfaces (wallpaper, bars): arrange, and answer their first commit
        let layer_output = self
            .space
            .outputs()
            .find(|o| {
                layer_map_for_output(o)
                    .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .cloned();
        let mut grab_keyboard: Option<WlSurface> = None;
        if let Some(output) = layer_output {
            let mut map = layer_map_for_output(&output);
            map.arrange();
            if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL) {
                let sent = with_states(surface, |st| {
                    st.data_map
                        .get::<LayerSurfaceData>()
                        .is_some_and(|d| d.lock().unwrap().initial_configure_sent)
                });
                if !sent {
                    layer.layer_surface().send_configure();
                }
                // a launcher asks for the keyboard: give it, until it closes
                let st = layer.cached_state();
                if st.keyboard_interactivity == KeyboardInteractivity::Exclusive
                    && matches!(st.layer, Layer::Top | Layer::Overlay)
                    && self.layer_kb.as_ref() != Some(layer.wl_surface())
                {
                    grab_keyboard = Some(layer.wl_surface().clone());
                }
            }
        }
        if let Some(s) = grab_keyboard {
            let serial = smithay::utils::SERIAL_COUNTER.next_serial();
            self.layer_kb = Some(s.clone());
            if let Some(kb) = self.seat.get_keyboard() {
                kb.set_focus(self, Some(s), serial);
            }
        }

        xdg_shell::handle_commit(&mut self.popups, &self.space, surface);
        resize_grab::handle_commit(&mut self.space, surface);
    }
}

impl BufferHandler for Ferro {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for Ferro {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

delegate_compositor!(Ferro);
delegate_shm!(Ferro);
