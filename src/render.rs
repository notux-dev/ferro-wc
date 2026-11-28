//! Shared rendering: window surfaces, borders and (TTY only) a tiny software cursor.
//! Everything is drawn through the camera: world -> screen = (world - origin) * zoom.

use std::time::Duration;

use smithay::{
    backend::renderer::{
        element::{
            render_elements,
            solid::{SolidColorBuffer, SolidColorRenderElement},
            surface::WaylandSurfaceRenderElement,
            utils::RescaleRenderElement,
            AsRenderElements, Kind,
        },
        gles::{element::PixelShaderElement, GlesRenderer},
    },
    desktop::layer_map_for_output,
    output::Output,
    wayland::shell::wlr_layer::Layer,
    utils::{Logical, Physical, Point, Rectangle, Scale, Size},
};

use crate::{
    config::{
        BORDER_FOCUS, BORDER_LOCKED, BORDER_MIN_PX, BORDER_NORMAL, BORDER_PICK, BORDER_WIDTH, HALO_COLOR, HALO_PAD, HALO_WIDTH, ROUTE_TRAIL_COLOR, ROUTE_TRAIL_PX,
    },
    halo,
    rotate::{self, Rotated},
    state::{wd, Ferro},
};

render_elements! {
    pub FerroElement<=GlesRenderer>;
    Surface = WaylandSurfaceRenderElement<GlesRenderer>,
    Scaled = RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Solid = SolidColorRenderElement,
    Rotated = Rotated<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    Shader = PixelShaderElement,
}

const CURSOR_FILL: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const CURSOR_EDGE: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const CURSOR_SIZE: i32 = 10;

/// The part of the canvas (world coordinates) that `out_geo` currently shows.
fn world_rect_of(state: &Ferro, out_geo: Rectangle<i32, Logical>) -> Rectangle<f64, Logical> {
    crate::canvas::view_world_rect(&state.view(), out_geo.to_f64())
}

/// Window bounding box including popups, in world coordinates.
fn window_world_bbox(state: &Ferro, window: &smithay::desktop::Window) -> Option<Rectangle<i32, Logical>> {
    let geo = state.space.element_geometry(window)?;
    let mut bb = window.bbox_with_popups();
    bb.loc += geo.loc - window.geometry().loc;
    if wd(window).angle.get() != 0.0 {
        // turned: the box that holds the whole rotated window
        if let Some((x0, y0, x1, y1)) = state.rotated_world_rect(window) {
            let (a, b) = (bb.loc.x.min(x0.floor() as i32), bb.loc.y.min(y0.floor() as i32));
            let (c, d) = ((bb.loc.x + bb.size.w).max(x1.ceil() as i32), (bb.loc.y + bb.size.h).max(y1.ceil() as i32));
            bb = Rectangle::new((a, b).into(), (c - a, d - b).into());
        }
    }
    Some(bb)
}

/// Elements for one output, in front-to-back order, positioned relative to the output.
pub fn output_elements(
    state: &Ferro,
    renderer: &mut GlesRenderer,
    output: &Output,
    draw_cursor: bool,
) -> Vec<FerroElement> {
    let mut elements: Vec<FerroElement> = Vec::new();
    let Some(out_geo) = state.space.output_geometry(output) else {
        return elements;
    };
    let view = state.view();
    let z = view.zoom;
    let unit = Scale::from(1.0);
    let visible_world = world_rect_of(state, out_geo);
    let out_loc = out_geo.loc.to_f64();

    // cursor on top (TTY has no host compositor to draw it for us); screen space, not scaled
    if draw_cursor {
        let s = state.ptr_screen;
        if out_geo.to_f64().contains(s) {
            let p: Point<i32, Physical> = Point::from((
                (s.x - out_loc.x).round() as i32,
                (s.y - out_loc.y).round() as i32,
            ));
            let mut bufs = state.cursor_bufs.borrow_mut();
            bufs[0].update((CURSOR_SIZE, CURSOR_SIZE), CURSOR_FILL);
            bufs[1].update((CURSOR_SIZE + 2, CURSOR_SIZE + 2), CURSOR_EDGE);
            let locs = [p, p - Point::from((1, 1))];
            for (buf, loc) in bufs.iter().zip(locs) {
                elements.push(FerroElement::Solid(SolidColorRenderElement::from_buffer(
                    buf as &SolidColorBuffer,
                    loc,
                    unit,
                    1.0,
                    Kind::Cursor,
                )));
            }
        }
    }

    // layer surfaces (swaybg wallpaper, bars): fixed to the screen, not to the canvas
    let layer_els = |renderer: &mut GlesRenderer, layers: [Layer; 2]| -> Vec<FerroElement> {
        let map = layer_map_for_output(output);
        let mut v = Vec::new();
        for layer in layers {
            for l in map.layers_on(layer).rev() {
                let Some(geo) = map.layer_geometry(l) else { continue };
                let loc: Point<i32, Physical> = Point::from((geo.loc.x, geo.loc.y));
                v.extend(
                    l.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(renderer, loc, unit, 1.0)
                        .into_iter()
                        .map(FerroElement::Surface),
                );
            }
        }
        v
    };
    elements.extend(layer_els(renderer, [Layer::Overlay, Layer::Top]));

    // shaders for turned windows, compiled the first time one is on screen
    let frame_no = state.frame_no.get().wrapping_add(1);
    state.frame_no.set(frame_no);
    if (view.angle != 0.0 || state.space.elements().any(|w| wd(w).angle.get() != 0.0)) && state.rot_shaders.borrow().is_none() {
        match rotate::compile(renderer) {
            Ok(s) => *state.rot_shaders.borrow_mut() = Some(s),
            Err(e) => eprintln!("ferro-wc: rotation shaders failed: {e:?}"),
        }
    }
    let shaders = state
        .rot_shaders
        .borrow()
        .as_ref()
        .map(|s| (s.tex.clone(), s.border.clone()));

    let focused = state.focused_window();
    let locked = state.cams[state.cur_group].lock.clone();
    let bw = BORDER_WIDTH;
    // thickness on screen: scales with the zoom, but never vanishes
    let bpx = ((bw as f64 * z).round() as i32).max(BORDER_MIN_PX);

    // halo outlines: drawn behind the windows (appended after them = further back)
    let mut halo_els: Vec<FerroElement> = Vec::new();
    {
        let t = ((HALO_WIDTH as f64 * z).round() as i32).max(2);
        let mut pool = state.halo_bufs.borrow_mut();
        let sx = |wx: i32| ((wx as f64 - view.origin.x) * z - out_loc.x).round() as i32;
        let sy = |wy: i32| ((wy as f64 - view.origin.y) * z - out_loc.y).round() as i32;
        let mut pieces: Vec<((i32, i32), (i32, i32))> = Vec::new();
        let turned = view.angle != 0.0;
        let fill = state.rot_shaders.borrow().as_ref().map(|x| x.fill.clone());
        for rects in state.halo_clusters() {
            for s in halo::contour(&rects, HALO_PAD) {
                if turned {
                    // the camera is turned: every piece is a turned rectangle
                    if let Some(prog) = fill.as_ref() {
                        let tw = t as f64 / z;
                        let (a, b) = (s.from as f64, s.to as f64);
                        let (a, b) = (if s.ext0 { a - tw } else { a }, if s.ext1 { b + tw } else { b });
                        let at = s.at as f64;
                        let e0 = if s.out < 0 { at - tw } else { at };
                        let (x0, y0, x1, y1) = if s.horizontal { (a, e0, b, e0 + tw) } else { (e0, a, e0 + tw, b) };
                        let sp = view.to_screen(Point::from(((x0 + x1) * 0.5, (y0 + y1) * 0.5)));
                        halo_els.push(FerroElement::Shader(rotate::rect_element(
                            prog,
                            (sp.x - out_loc.x, sp.y - out_loc.y),
                            ((x1 - x0) * z, (y1 - y0) * z),
                            view.angle,
                            HALO_COLOR,
                        )));
                    }
                    continue;
                }
                let (a, b) = if s.horizontal { (sx(s.from), sx(s.to)) } else { (sy(s.from), sy(s.to)) };
                let e = if s.horizontal { sy(s.at) } else { sx(s.at) };
                // the line sits just outside the padded edge; ends overlap to close corners
                let e0 = if s.out < 0 { e - t } else { e };
                let (a, b) = (if s.ext0 { a - t } else { a }, if s.ext1 { b + t } else { b });
                pieces.push(if s.horizontal {
                    ((a, e0), (b - a, t))
                } else {
                    ((e0, a), (t, b - a))
                });
            }
        }
        // turned windows: a turned ring of their own
        if let Some((_, border_prog)) = shaders.as_ref() {
            for window in state.space.elements() {
                if wd(window).restore.get().is_some() || !state.tilted(window) {
                    continue;
                }
                let (Some(g), Some(c)) = (state.space.element_geometry(window), state.window_centre(window)) else {
                    continue;
                };
                let sp = view.to_screen(Point::from(c));
                let pivot = (sp.x - out_loc.x, sp.y - out_loc.y);
                let e = 2.0 * (BORDER_WIDTH + HALO_PAD) as f64 * z;
                halo_els.push(FerroElement::Shader(rotate::border_element(
                    border_prog,
                    pivot,
                    (g.size.w as f64 * z + e, g.size.h as f64 * z + e),
                    t as f64,
                    wd(window).angle.get() + view.angle,
                    HALO_COLOR,
                )));
            }
        }
        while pool.len() < pieces.len() {
            pool.push(SolidColorBuffer::default());
        }
        for (buf, (loc, size)) in pool.iter_mut().zip(pieces) {
            buf.update(size, HALO_COLOR);
            halo_els.push(FerroElement::Solid(SolidColorRenderElement::from_buffer(
                &*buf as &SolidColorBuffer,
                Point::<i32, Physical>::from(loc),
                unit,
                1.0,
                Kind::Unspecified,
            )));
        }
    }

    // trails of flying windows: fading dots, drawn behind everything
    {
        let mut pool = state.trail_bufs.borrow_mut();
        let mut dots: Vec<(Point<i32, Physical>, i32, f64)> = Vec::new();
        for window in state.space.elements() {
            let t = wd(window).trail.borrow();
            let n = t.len();
            for (i, &(wx, wy)) in t.iter().enumerate() {
                let f = (i + 1) as f64 / n as f64; // 0 = tail, 1 = newest
                let px = ((ROUTE_TRAIL_PX * f).round() as i32).max(1);
                let sp = view.to_screen(Point::from((wx, wy)));
                let cx = (sp.x - out_loc.x).round() as i32;
                let cy = (sp.y - out_loc.y).round() as i32;
                dots.push((Point::from((cx - px / 2, cy - px / 2)), px, 0.85 * f.powf(1.5)));
            }
        }
        while pool.len() < dots.len() {
            pool.push(SolidColorBuffer::default());
        }
        for (buf, (loc, px, alpha)) in pool.iter_mut().zip(dots) {
            buf.update((px, px), ROUTE_TRAIL_COLOR);
            halo_els.push(FerroElement::Solid(SolidColorRenderElement::from_buffer(
                &*buf as &SolidColorBuffer,
                loc,
                unit,
                alpha as f32,
                Kind::Unspecified,
            )));
        }
    }

    for window in state.space.elements().rev() {
        let Some(geo) = state.space.element_geometry(window) else {
            continue;
        };

        // cull what is off screen (popups included)
        // the window's own turn plus the camera's
        let angle = {
            let a = (wd(window).angle.get() + view.angle).rem_euclid(std::f64::consts::TAU);
            if a < 1e-6 || a > std::f64::consts::TAU - 1e-6 { 0.0 } else { a }
        };
        let gum = if angle != 0.0 { None } else { state.gummy_rect(window) };
        let mut bbox = window_world_bbox(state, window).unwrap_or(geo);
        if let Some((a, b, c, d)) = gum {
            let (x0, y0) = (bbox.loc.x.min(a.floor() as i32), bbox.loc.y.min(b.floor() as i32));
            let (x1, y1) = ((bbox.loc.x + bbox.size.w).max(c.ceil() as i32), (bbox.loc.y + bbox.size.h).max(d.ceil() as i32));
            bbox = Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into());
        }
        bbox.loc -= Point::from((bw, bw));
        bbox.size += (2 * bw, 2 * bw).into();
        if !bbox.to_f64().overlaps(visible_world) {
            continue;
        }

        // window surfaces (+ popups): laid out in unscaled world px, then scaled around (0, 0)
        //   screen = (world - origin) * z - out_loc  =  (world - origin - out_loc / z) * z
        let g0 = window.geometry().loc;
        let picking = state.pick.as_ref().is_some_and(|(w, _)| w == window);
        let color = if picking {
            BORDER_PICK
        } else if locked.as_ref() == Some(window) {
            BORDER_LOCKED
        } else if Some(window) == focused.as_ref() {
            BORDER_FOCUS
        } else {
            BORDER_NORMAL
        };
        if let (true, Some((tex_prog, border_prog)), Some(c)) = (angle != 0.0, shaders.as_ref(), state.window_centre(window)) {
            // turned window: the shader draws the picture and the border
            let sp = view.to_screen(Point::from(c));
            let pivot = (sp.x - out_loc.x, sp.y - out_loc.y);
            // lay the window out so its centre lands on the pivot; the shader does the turning
            let at: Point<i32, Physical> = Point::from((
                (pivot.0 / z - geo.size.w as f64 * 0.5 - g0.x as f64).round() as i32,
                (pivot.1 / z - geo.size.h as f64 * 0.5 - g0.y as f64).round() as i32,
            ));
            for e in window.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(renderer, at, unit, 1.0) {
                let scaled = RescaleRenderElement::from_element(e, Point::from((0, 0)), Scale::from(z));
                elements.push(FerroElement::Rotated(Rotated::new(
                    scaled,
                    tex_prog.clone(),
                    pivot,
                    angle,
                    frame_no,
                )));
            }
            elements.push(FerroElement::Shader(rotate::border_element(
                border_prog,
                pivot,
                (geo.size.w as f64 * z, geo.size.h as f64 * z),
                bpx as f64,
                angle,
                color,
            )));
            continue;
        }
        if let Some((gx0, gy0, gx1, gy1)) = gum {
            // gummy: lay the window out at its visual top-left, then stretch it from there
            let vx = ((gx0 - view.origin.x) * z - out_loc.x).round() as i32;
            let vy = ((gy0 - view.origin.y) * z - out_loc.y).round() as i32;
            let sc = Scale::from((
                z * (gx1 - gx0) / (geo.size.w.max(1) as f64),
                z * (gy1 - gy0) / (geo.size.h.max(1) as f64),
            ));
            let at: Point<i32, Physical> = Point::from((vx - g0.x, vy - g0.y));
            let surfaces =
                window.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(renderer, at, unit, 1.0);
            for e in surfaces {
                elements.push(FerroElement::Scaled(RescaleRenderElement::from_element(
                    e,
                    Point::from((vx, vy)),
                    sc,
                )));
            }
        } else {
            // window surfaces (+ popups): laid out in unscaled world px, then scaled around (0, 0)
            //   screen = (world - origin) * z - out_loc  =  (world - origin - out_loc / z) * z
            let render_loc = (geo.loc - g0).to_f64();
            let at: Point<i32, Physical> = Point::from((
                (render_loc.x - view.origin.x - out_loc.x / z).round() as i32,
                (render_loc.y - view.origin.y - out_loc.y / z).round() as i32,
            ));
            let surfaces =
                window.render_elements::<WaylandSurfaceRenderElement<GlesRenderer>>(renderer, at, unit, 1.0);
            for e in surfaces {
                if (z - 1.0).abs() < 1e-9 {
                    elements.push(FerroElement::Surface(e));
                } else {
                    elements.push(FerroElement::Scaled(RescaleRenderElement::from_element(
                        e,
                        Point::from((0, 0)),
                        Scale::from(z),
                    )));
                }
            }
        }

        // border, drawn just outside the window's geometry, in screen px
        let sx = |wx: f64| ((wx - view.origin.x) * z - out_loc.x).round() as i32;
        let sy = |wy: f64| ((wy - view.origin.y) * z - out_loc.y).round() as i32;
        let (gx0, gy0, gx1, gy1) = gum.unwrap_or((
            geo.loc.x as f64,
            geo.loc.y as f64,
            (geo.loc.x + geo.size.w) as f64,
            (geo.loc.y + geo.size.h) as f64,
        ));
        let (x0, y0) = (sx(gx0), sy(gy0));
        let (x1, y1) = (sx(gx1), sy(gy1));
        let (w, h) = (x1 - x0, y1 - y0);
        let rects = [
            ((x0 - bpx, y0 - bpx), (w + 2 * bpx, bpx)),
            ((x0 - bpx, y1), (w + 2 * bpx, bpx)),
            ((x0 - bpx, y0), (bpx, h)),
            ((x1, y0), (bpx, h)),
        ];
        let mut bufs = wd(window).borders.borrow_mut();
        for (buf, (loc, size)) in bufs.iter_mut().zip(rects) {
            buf.update(size, color);
            elements.push(FerroElement::Solid(SolidColorRenderElement::from_buffer(
                &*buf as &SolidColorBuffer,
                Point::<i32, Physical>::from(loc),
                unit,
                1.0,
                Kind::Unspecified,
            )));
        }
    }

    elements.extend(halo_els);
    elements.extend(layer_els(renderer, [Layer::Bottom, Layer::Background]));
    elements
}

/// Frame callbacks for the windows that are actually on this output right now.
/// Windows far away on the canvas simply wait until they come into view.
pub fn send_frames(state: &Ferro, output: &Output) {
    let Some(out_geo) = state.space.output_geometry(output) else {
        return;
    };
    let visible = world_rect_of(state, out_geo);
    let now = state.start_time.elapsed();
    for layer in layer_map_for_output(output).layers() {
        layer.send_frame(output, now, Some(Duration::ZERO), |_, _| Some(output.clone()));
    }
    for window in state.space.elements() {
        let on_screen = window_world_bbox(state, window).is_some_and(|b| b.to_f64().overlaps(visible));
        if on_screen {
            window.send_frame(output, now, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
    }
}
