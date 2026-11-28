//! Screenshots: render the output once more into an offscreen texture and save it as PNG
//! to ~/Pictures/ferro-<unix time>.png.

use std::{fs::File, io::BufWriter, path::PathBuf};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            Bind, ExportMem, Offscreen, TextureMapping,
        },
    },
    output::Output,
    utils::{Buffer, Rectangle, Size, Transform},
};

use crate::{config::BACKGROUND, render::output_elements, state::Ferro};

pub fn capture(state: &Ferro, renderer: &mut GlesRenderer, output: &Output) -> Result<PathBuf, String> {
    let mode = output.current_mode().ok_or("output has no mode")?;
    let size = mode.size;
    let buf_size: Size<i32, Buffer> = (size.w, size.h).into();

    let mut tex: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, buf_size)
        .map_err(|e| format!("offscreen buffer: {e:?}"))?;
    let elements = output_elements(state, renderer, output, false);
    let mut fb = renderer.bind(&mut tex).map_err(|e| format!("bind: {e:?}"))?;
    // untransformed, so the picture is right side up whatever the backend does on screen
    let mut tracker = OutputDamageTracker::new(size, 1.0, Transform::Normal);
    tracker
        .render_output(renderer, &mut fb, 0, &elements, BACKGROUND)
        .map_err(|e| format!("render: {e:?}"))?;
    let mapping = renderer
        .copy_framebuffer(&fb, Rectangle::from_size(buf_size), Fourcc::Abgr8888)
        .map_err(|e| format!("copy: {e:?}"))?;
    let flipped = mapping.flipped();
    let data = renderer.map_texture(&mapping).map_err(|e| format!("map: {e:?}"))?;

    let (w, h) = (size.w as usize, size.h as usize);
    if data.len() < w * h * 4 {
        return Err("short framebuffer copy".into());
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        let src = if flipped { h - 1 - row } else { row };
        for px in data[src * w * 4..(src + 1) * w * 4].chunks_exact(4) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }

    let dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Pictures"))
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("ferro-{secs}.png"));
    let file = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&rgba))
        .map_err(|e| format!("png: {e}"))?;
    Ok(path)
}

impl Ferro {
    /// Take the pending screenshot, if one was asked for. Backends call this once per frame.
    pub fn take_pending_screenshot(&mut self, renderer: &mut GlesRenderer, output: &Output) {
        if !self.screenshot_pending {
            return;
        }
        self.screenshot_pending = false;
        match capture(self, renderer, output) {
            Ok(p) => eprintln!("ferro-wc: screenshot saved to {}", p.display()),
            Err(e) => eprintln!("ferro-wc: screenshot failed: {e}"),
        }
    }
}
