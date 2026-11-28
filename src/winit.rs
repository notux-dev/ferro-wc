use smithay::{
    backend::{
        renderer::damage::OutputDamageTracker,
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Rectangle, Transform},
};

use crate::{config::BACKGROUND, render::{output_elements, send_frames}, CalloopData, Ferro};

pub fn init_winit(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
) -> Result<(), Box<dyn std::error::Error>> {
    let display_handle = &mut data.display_handle;
    let state = &mut data.state;

    let (mut backend, winit) = winit::init()?;

    let mode = Mode {
        size: backend.window_size(),
        refresh: 60_000,
    };

    let output = Output::new(
        "winit".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "ferro-wc".into(),
            model: "winit".into(),
        },
    );
    let _global = output.create_global::<Ferro>(display_handle);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);

    state.space.map_output(&output, (0, 0));

    let mut damage_tracker = OutputDamageTracker::from_output(&output);

    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);

    event_loop.handle().insert_source(winit, move |event, _, data| {
        let display = &mut data.display_handle;
        let state = &mut data.state;

        match event {
            WinitEvent::Resized { size, .. } => {
                output.change_current_state(
                    Some(Mode {
                        size,
                        refresh: 60_000,
                    }),
                    None,
                    None,
                    None,
                );
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                state.physics_tick();
                let size = backend.window_size();
                let damage = Rectangle::from_size(size);
                let age = backend.buffer_age().unwrap_or(0);

                let idle;
                {
                    let (renderer, mut framebuffer) = backend.bind().unwrap();

                    let elements = output_elements(state, renderer, &output, false);

                    let result = damage_tracker
                        .render_output(renderer, &mut framebuffer, age, &elements, BACKGROUND)
                        .unwrap();
                    idle = result.damage.is_none();
                }
                // only swap when something was actually drawn
                if idle {
                    std::thread::sleep(std::time::Duration::from_millis(4));
                } else {
                    backend.submit(Some(&[damage])).unwrap();
                }

                state.take_pending_screenshot(backend.renderer(), &output);
                send_frames(state, &output);

                state.space.refresh();
                state.popups.cleanup();
                let _ = display.flush_clients();

                backend.window().request_redraw();
            }
            WinitEvent::CloseRequested => {
                state.loop_signal.stop();
            }
            _ => (),
        };
    })?;

    Ok(())
}
