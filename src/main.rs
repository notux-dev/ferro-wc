#![allow(irrefutable_let_patterns)]

mod canvas;
mod config;
mod gather;
mod grabs;
mod gummy;
mod halo;
mod handlers;
mod input;
mod physics;
mod render;
mod rotate;
mod route;
mod screenshot;
mod state;
mod tty;
mod winit;

use smithay::{
    backend::session::{libseat::LibSeatSession, Session},
    reexports::{
        calloop::EventLoop,
        wayland_server::{Display, DisplayHandle},
    },
};
pub use state::Ferro;

pub struct CalloopData {
    state: Ferro,
    display_handle: DisplayHandle,
}

const USAGE: &str = "usage: ferro-wc [--tty | --winit] [-c <command>]\n\
  --tty     run on a bare TTY (DRM/libinput); default when no DISPLAY/WAYLAND_DISPLAY\n\
  --winit   run nested in a window under X11/Wayland\n\
  -c <cmd>  start <cmd> instead of the autostart list";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let force_tty = args.iter().any(|a| a == "--tty");
    let force_winit = args.iter().any(|a| a == "--winit");
    let nested = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    let use_tty = force_tty || (!force_winit && !nested);
    let command = args
        .iter()
        .position(|a| a == "-c" || a == "--command")
        .and_then(|i| args.get(i + 1))
        .cloned();

    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        return Err("XDG_RUNTIME_DIR is not set (log in via a login manager/logind, or export it to a user-owned 0700 directory)".into());
    }

    let mut event_loop: EventLoop<'static, CalloopData> = EventLoop::try_new()?;
    let display: Display<Ferro> = Display::new()?;
    let display_handle = display.handle();

    if use_tty {
        let (session, notifier) =
            LibSeatSession::new().map_err(|e| format!("cannot open a session (libseat): {e}\nrun ferro-wc from a real TTY, with seatd or logind available"))?;
        let seat_name = session.seat();
        let state = Ferro::new(&mut event_loop, display, &seat_name);
        let mut data = CalloopData {
            state,
            display_handle,
        };
        tty::init_tty(&mut event_loop, &mut data, session, notifier)?;
        run(event_loop, data, command)
    } else {
        let state = Ferro::new(&mut event_loop, display, "winit");
        let mut data = CalloopData {
            state,
            display_handle,
        };
        crate::winit::init_winit(&mut event_loop, &mut data)?;
        run(event_loop, data, command)
    }
}

fn run(
    mut event_loop: EventLoop<'static, CalloopData>,
    mut data: CalloopData,
    command: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        Some(cmd) => data.state.spawn(&[cmd.as_str()]),
        None => config::AUTOSTART.iter().for_each(|c| data.state.spawn(c)),
    }

    event_loop.run(None, &mut data, |data| {
        data.state.space.refresh();
        data.state.popups.cleanup();
        let _ = data.display_handle.flush_clients();
    })?;

    Ok(())
}
