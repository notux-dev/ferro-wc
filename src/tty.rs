//! TTY backend: libseat session + udev + DRM/GBM/GLES + libinput.
//! Single GPU (the primary one), any number of monitors.

use std::{collections::HashMap, time::Duration};

use smithay::{
    backend::{
        allocator::{
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
            DrmDevice, DrmDeviceFd, DrmEvent,
        },
        egl::{context::ContextPriority, EGLContext, EGLDevice, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::gles::GlesRenderer,
        session::{
            libseat::{LibSeatSession, LibSeatSessionNotifier},
            Event as SessionEvent, Session,
        },
        udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent},
    },
    output::{Mode as WlMode, Output, PhysicalProperties},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        drm::control::{connector, crtc, ModeTypeFlags},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::DeviceFd,
};
use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

use crate::{
    config::BACKGROUND,
    render::{output_elements, send_frames, FerroElement},
    CalloopData, Ferro,
};

type Alloc = GbmAllocator<DrmDeviceFd>;
type Exporter = GbmFramebufferExporter<DrmDeviceFd>;
type TtyDrmOutput = DrmOutput<Alloc, Exporter, (), DrmDeviceFd>;

const COLOR_FORMATS: &[Fourcc] = &[Fourcc::Abgr8888, Fourcc::Argb8888];

pub struct TtyOutput {
    pub output: Output,
    pub drm_output: TtyDrmOutput,
    global: GlobalId,
}

pub struct Tty {
    pub session: LibSeatSession,
    pub renderer: GlesRenderer,
    pub manager: DrmOutputManager<Alloc, Exporter, (), DrmDeviceFd>,
    pub scanner: DrmScanner,
    pub outputs: HashMap<crtc::Handle, TtyOutput>,
    /// dev_id of our GPU, to filter udev events.
    pub dev_id: u64,
}

pub fn init_tty(
    event_loop: &mut EventLoop<CalloopData>,
    data: &mut CalloopData,
    session: LibSeatSession,
    notifier: LibSeatSessionNotifier,
) -> Result<(), Box<dyn std::error::Error>> {
    let seat = session.seat();
    let handle = event_loop.handle();

    // ---- pick the GPU ------------------------------------------------------
    let gpu_path = match primary_gpu(&seat)? {
        Some(p) => p,
        None => all_gpus(&seat)?.into_iter().next().ok_or("no GPU found")?,
    };
    eprintln!("ferro-wc: using GPU {}", gpu_path.display());

    // ---- DRM / GBM / EGL / GLES -------------------------------------------
    let fd = session
        .clone()
        .open(
            &gpu_path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )
        .map_err(|e| format!("cannot open {}: {e}", gpu_path.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));

    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let dev_id = {
        use smithay::backend::drm::DrmNode;
        DrmNode::from_file(&fd).map(|n| n.dev_id()).unwrap_or(0)
    };
    let gbm = GbmDevice::new(fd)?;

    let egl_display = unsafe { EGLDisplay::new(gbm.clone())? };
    let egl_device = EGLDevice::device_for_display(&egl_display)?;
    if egl_device.is_software() {
        return Err("only a software EGL renderer is available (no GPU acceleration)".into());
    }
    let render_node = egl_device.try_get_render_node().ok().flatten();
    let egl_context = EGLContext::new_with_priority(&egl_display, ContextPriority::High)?;
    let renderer = unsafe { GlesRenderer::new(egl_context)? };

    let render_formats = renderer
        .egl_context()
        .dmabuf_render_formats()
        .iter()
        .copied()
        .collect::<FormatSet>();

    let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let exporter = GbmFramebufferExporter::new(gbm.clone(), render_node.into());
    let manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm),
        COLOR_FORMATS.iter().copied(),
        render_formats,
    );

    data.state.tty = Some(Tty {
        session: session.clone(),
        renderer,
        manager,
        scanner: DrmScanner::new(),
        outputs: HashMap::new(),
        dev_id,
    });

    // ---- libinput ----------------------------------------------------------
    let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.into());
    libinput
        .udev_assign_seat(&seat)
        .map_err(|_| "libinput: cannot assign seat")?;
    let libinput_backend = LibinputInputBackend::new(libinput.clone());

    handle
        .insert_source(libinput_backend, |mut event, _, data| {
            if let InputEvent::DeviceAdded { device } = &mut event {
                // touchpads: tap-to-click is what people expect
                let _ = device.config_tap_set_enabled(true);
            }
            data.state.process_input_event(event);
        })
        .map_err(|e| format!("libinput source: {e}"))?;

    // ---- session (VT switching) -------------------------------------------
    handle
        .insert_source(notifier, move |event, _, data| match event {
            SessionEvent::PauseSession => {
                libinput.suspend();
                if let Some(tty) = data.state.tty.as_mut() {
                    tty.manager.pause();
                }
            }
            SessionEvent::ActivateSession => {
                if libinput.resume().is_err() {
                    eprintln!("ferro-wc: failed to resume libinput");
                }
                let crtcs: Vec<_> = match data.state.tty.as_mut() {
                    Some(tty) => {
                        if let Err(e) = tty.manager.activate(false) {
                            eprintln!("ferro-wc: failed to re-activate DRM: {e}");
                        }
                        tty.outputs.keys().copied().collect()
                    }
                    None => return,
                };
                for crtc in crtcs {
                    data.state.tty_render(crtc);
                }
            }
        })
        .map_err(|e| format!("session source: {e}"))?;

    // ---- DRM vblank --------------------------------------------------------
    handle
        .insert_source(drm_notifier, |event, _, data| match event {
            DrmEvent::VBlank(crtc) => data.state.tty_vblank(crtc),
            DrmEvent::Error(e) => eprintln!("ferro-wc: drm error: {e:?}"),
        })
        .map_err(|e| format!("drm source: {e}"))?;

    // ---- hotplug -----------------------------------------------------------
    let udev = UdevBackend::new(&seat)?;
    handle
        .insert_source(udev, |event, _, data| {
            if let UdevEvent::Changed { device_id } = event {
                if data.state.tty.as_ref().is_some_and(|t| t.dev_id == device_id) {
                    data.state.tty_scan();
                }
            }
        })
        .map_err(|e| format!("udev source: {e}"))?;

    std::env::set_var("WAYLAND_DISPLAY", &data.state.socket_name);
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    std::env::set_var("XDG_CURRENT_DESKTOP", "ferro");

    data.state.tty_scan();
    if data.state.tty.as_ref().is_some_and(|t| t.outputs.is_empty()) {
        eprintln!("ferro-wc: no connected monitors found");
    }

    Ok(())
}

impl Ferro {
    /// Rescan connectors and create/destroy outputs accordingly.
    pub fn tty_scan(&mut self) {
        let Some(mut tty) = self.tty.take() else { return };

        match tty.scanner.scan_connectors(tty.manager.device()) {
            Ok(result) => {
                for event in result.iter() {
                    match event {
                        DrmScanEvent::Connected {
                            connector,
                            crtc: Some(crtc),
                        } => self.tty_connect(&mut tty, connector, crtc),
                        DrmScanEvent::Disconnected {
                            crtc: Some(crtc), ..
                        } => self.tty_disconnect(&mut tty, crtc),
                        _ => {}
                    }
                }
            }
            Err(e) => eprintln!("ferro-wc: connector scan failed: {e}"),
        }

        self.tty = Some(tty);
    }

    fn tty_connect(&mut self, tty: &mut Tty, connector: connector::Info, crtc: crtc::Handle) {
        let name = format!("{}-{}", connector.interface().as_str(), connector.interface_id());
        let Some(mode) = connector
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or_else(|| connector.modes().first())
            .copied()
        else {
            eprintln!("ferro-wc: {name} has no modes");
            return;
        };
        let wl_mode = WlMode::from(mode);

        let (pw, ph) = connector.size().unwrap_or((0, 0));
        let output = Output::new(
            name.clone(),
            PhysicalProperties {
                size: (pw as i32, ph as i32).into(),
                subpixel: connector.subpixel().into(),
                make: "ferro-wc".into(),
                model: "drm".into(),
            },
        );

        let x: i32 = self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o))
            .map(|g| g.size.w)
            .sum();
        let position = (x, 0);
        output.set_preferred(wl_mode);
        output.change_current_state(Some(wl_mode), None, None, Some(position.into()));

        let drm_output = match tty.manager.initialize_output::<_, FerroElement>(
            crtc,
            mode,
            &[connector.handle()],
            &output,
            None,
            &mut tty.renderer,
            &DrmOutputRenderElements::default(),
        ) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("ferro-wc: failed to set up {name}: {e}");
                return;
            }
        };

        let global = output.create_global::<Ferro>(&self.display_handle);
        self.space.map_output(&output, position);
        eprintln!(
            "ferro-wc: output {name} {}x{}@{}",
            wl_mode.size.w,
            wl_mode.size.h,
            wl_mode.refresh / 1000
        );

        tty.outputs.insert(
            crtc,
            TtyOutput {
                output,
                drm_output,
                global,
            },
        );

        self.loop_handle.insert_idle(move |data| data.state.tty_render(crtc));
    }

    fn tty_disconnect(&mut self, tty: &mut Tty, crtc: crtc::Handle) {
        if let Some(out) = tty.outputs.remove(&crtc) {
            self.space.unmap_output(&out.output);
            self.display_handle.remove_global::<Ferro>(out.global);
        }
    }

    pub fn tty_vblank(&mut self, crtc: crtc::Handle) {
        let Some(tty) = self.tty.as_mut() else { return };
        let Some(out) = tty.outputs.get(&crtc) else { return };
        if let Err(e) = out.drm_output.frame_submitted() {
            eprintln!("ferro-wc: frame_submitted: {e:?}");
        }
        // give clients ~60% of the frame to draw before we repaint (lower latency)
        let delay = frame_duration(&out.output).mul_f64(0.6);
        self.schedule_render(crtc, delay);
    }

    fn schedule_render(&self, crtc: crtc::Handle, delay: Duration) {
        let timer = Timer::from_duration(delay);
        let _ = self.loop_handle.insert_source(timer, move |_, _, data| {
            data.state.tty_render(crtc);
            TimeoutAction::Drop
        });
    }

    pub fn tty_render(&mut self, crtc: crtc::Handle) {
        self.physics_tick();
        let Some(mut tty) = self.tty.take() else { return };
        let mut retry_in: Option<Duration> = None;
        if self.screenshot_pending {
            if let Some(out) = tty.outputs.get(&crtc) {
                let output = out.output.clone();
                self.take_pending_screenshot(&mut tty.renderer, &output);
            }
        }

        if let Some(out) = tty.outputs.get_mut(&crtc) {
            let output = out.output.clone();
            let elements = output_elements(self, &mut tty.renderer, &output, true);

            match out
                .drm_output
                .render_frame(&mut tty.renderer, &elements, BACKGROUND, FrameFlags::DEFAULT)
            {
                Ok(result) => {
                    if result.is_empty {
                        // nothing changed: look again in about a frame
                        retry_in = Some(frame_duration(&output));
                    } else if let Err(e) = out.drm_output.queue_frame(()) {
                        eprintln!("ferro-wc: queue_frame: {e:?}");
                        retry_in = Some(Duration::from_millis(100));
                    }
                }
                Err(e) => {
                    eprintln!("ferro-wc: render error: {e:?}");
                    retry_in = Some(Duration::from_millis(100));
                }
            }

            // frame callbacks every pass, so clients never stall on an empty frame
            send_frames(self, &output);
        }

        self.tty = Some(tty);
        if let Some(delay) = retry_in {
            self.schedule_render(crtc, delay);
        }
    }
}

fn frame_duration(output: &Output) -> Duration {
    let refresh = output.current_mode().map(|m| m.refresh).unwrap_or(60_000).max(1);
    Duration::from_micros(1_000_000_000 / refresh as u64)
}
