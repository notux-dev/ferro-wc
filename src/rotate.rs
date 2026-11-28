//! Free window rotation. A rotated window is drawn by a texture shader that looks each screen
//! pixel up in the unrotated window (so no extra render pass is needed), its border by a pixel
//! shader, and the pointer is mapped back through the inverse rotation.
//!
//! Plain rigid rotation about the window's centre: no jelly, no trail.

use smithay::{
    backend::renderer::{
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{
            element::PixelShaderElement, GlesError, GlesFrame, GlesPixelProgram, GlesRenderer,
            GlesTexProgram, Uniform, UniformName, UniformType,
        },
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    desktop::{space::SpaceElement, Window},
    utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Transform},
};

use crate::{
    config::{ROTATE_SNAP_DEG, ROTATE_STEP_DEG},
    state::{wd, Ferro},
};

const TEX_SHADER: &str = r#"
#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

uniform vec2 texsize;  // texture size, buffer px
uniform vec2 k;        // buffer px per screen px
uniform vec2 bc;       // pivot, buffer px
uniform vec2 lo;       // source rect, buffer px
uniform vec2 hi;
uniform vec2 rot;      // cos, sin of the window's angle

void main() {
    vec2 b = v_coords * texsize;
    vec2 p = (b - bc) / k;                                   // screen px from the pivot
    vec2 q = vec2(rot.x * p.x + rot.y * p.y, -rot.y * p.x + rot.x * p.y);  // rotate back
    vec2 s = bc + q * k;                                     // where that is in the window
    vec2 d = min((s - lo) / k, (hi - s) / k);                // px to the nearest edge, inside
    float cover = clamp(min(d.x, d.y) + 0.5, 0.0, 1.0);
    if (cover <= 0.0) {
        gl_FragColor = vec4(0.0);
        return;
    }
    vec2 uv = clamp(s, lo + 0.5, hi - 0.5) / texsize;
    vec4 color = texture2D(tex, uv);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    gl_FragColor = color * (alpha * cover);
}
"#;

const BORDER_SHADER: &str = r#"
precision highp float;
uniform float alpha;
uniform vec2 size;
varying vec2 v_coords;

uniform vec2 half_size;   // half of the window, px
uniform float bw;         // border thickness, px
uniform vec2 rot;
uniform vec4 color;

void main() {
    vec2 p = (v_coords - 0.5) * size;
    vec2 q = vec2(rot.x * p.x + rot.y * p.y, -rot.y * p.x + rot.x * p.y);
    vec2 a = abs(q);
    float outer = min(half_size.x + bw - a.x, half_size.y + bw - a.y);
    float inner = max(a.x - half_size.x, a.y - half_size.y);
    float cover = clamp(outer + 0.5, 0.0, 1.0) * clamp(inner + 0.5, 0.0, 1.0);
    gl_FragColor = color * (alpha * cover);
}
"#;

const RECT_SHADER: &str = r#"
precision highp float;
uniform float alpha;
uniform vec2 size;
varying vec2 v_coords;

uniform vec2 half_size;
uniform vec2 rot;
uniform vec4 color;

void main() {
    vec2 p = (v_coords - 0.5) * size;
    vec2 q = vec2(rot.x * p.x + rot.y * p.y, -rot.y * p.x + rot.x * p.y);
    vec2 a = abs(q);
    float cover = clamp(min(half_size.x - a.x, half_size.y - a.y) + 0.5, 0.0, 1.0);
    gl_FragColor = color * (alpha * cover);
}
"#;

pub struct Shaders {
    pub tex: GlesTexProgram,
    pub border: GlesPixelProgram,
    pub fill: GlesPixelProgram,
}

pub fn compile(renderer: &mut GlesRenderer) -> Result<Shaders, GlesError> {
    let tex = renderer.compile_custom_texture_shader(
        TEX_SHADER,
        &[
            UniformName::new("texsize", UniformType::_2f),
            UniformName::new("k", UniformType::_2f),
            UniformName::new("bc", UniformType::_2f),
            UniformName::new("lo", UniformType::_2f),
            UniformName::new("hi", UniformType::_2f),
            UniformName::new("rot", UniformType::_2f),
        ],
    )?;
    let border = renderer.compile_custom_pixel_shader(
        BORDER_SHADER,
        &[
            UniformName::new("half_size", UniformType::_2f),
            UniformName::new("bw", UniformType::_1f),
            UniformName::new("rot", UniformType::_2f),
            UniformName::new("color", UniformType::_4f),
        ],
    )?;
    let fill = renderer.compile_custom_pixel_shader(
        RECT_SHADER,
        &[
            UniformName::new("half_size", UniformType::_2f),
            UniformName::new("rot", UniformType::_2f),
            UniformName::new("color", UniformType::_4f),
        ],
    )?;
    Ok(Shaders { tex, border, fill })
}

/// Bounding box of `rect` turned by `angle` about `pivot` (any units).
pub fn rotated_bbox(rect: (f64, f64, f64, f64), pivot: (f64, f64), angle: f64) -> (f64, f64, f64, f64) {
    let (s, c) = angle.sin_cos();
    let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in [(rect.0, rect.1), (rect.2, rect.1), (rect.2, rect.3), (rect.0, rect.3)] {
        let (dx, dy) = (x - pivot.0, y - pivot.1);
        let (rx, ry) = (pivot.0 + c * dx - s * dy, pivot.1 + s * dx + c * dy);
        b = (b.0.min(rx), b.1.min(ry), b.2.max(rx), b.3.max(ry));
    }
    b
}

/// The point that ends up at `p` after turning by `angle` about `pivot` (the inverse map).
pub fn unrotate(p: (f64, f64), pivot: (f64, f64), angle: f64) -> (f64, f64) {
    let (s, c) = angle.sin_cos();
    let (dx, dy) = (p.0 - pivot.0, p.1 - pivot.1);
    (pivot.0 + c * dx + s * dy, pivot.1 - s * dx + c * dy)
}

/// Snap to the nearest multiple of 90 degrees when close to one.
pub fn snap(angle: f64) -> f64 {
    let q = std::f64::consts::FRAC_PI_2;
    let near = (angle / q).round() * q;
    if (angle - near).abs() < ROTATE_SNAP_DEG.to_radians() {
        near
    } else {
        angle
    }
}

/// Wraps a window surface element and draws it turned by `angle` about `pivot` (screen px).
pub struct Rotated<E> {
    inner: E,
    program: GlesTexProgram,
    geo: Rectangle<i32, Physical>,
    src: Rectangle<f64, Buffer>,
    commit: CommitCounter,
    uniforms: Vec<Uniform<'static>>,
}

impl<E: Element> Rotated<E> {
    pub fn new(inner: E, program: GlesTexProgram, pivot: (f64, f64), angle: f64, frame_no: usize) -> Self {
        let g = inner.geometry(Scale::from(1.0));
        let src = inner.src();
        let (x0, y0, x1, y1) = rotated_bbox(
            (
                g.loc.x as f64,
                g.loc.y as f64,
                (g.loc.x + g.size.w) as f64,
                (g.loc.y + g.size.h) as f64,
            ),
            pivot,
            angle,
        );
        let (bx0, by0) = (x0.floor() as i32, y0.floor() as i32);
        let geo = Rectangle::new((bx0, by0).into(), (x1.ceil() as i32 - bx0, y1.ceil() as i32 - by0).into());

        // buffer px per screen px, and the source rectangle stretched over the whole bounding box
        let k = (src.size.w / g.size.w.max(1) as f64, src.size.h / g.size.h.max(1) as f64);
        let sloc = (
            src.loc.x + (geo.loc.x - g.loc.x) as f64 * k.0,
            src.loc.y + (geo.loc.y - g.loc.y) as f64 * k.1,
        );
        let ssrc = Rectangle::<f64, Buffer>::new(
            (sloc.0, sloc.1).into(),
            (geo.size.w as f64 * k.0, geo.size.h as f64 * k.1).into(),
        );
        let bc = (
            src.loc.x + (pivot.0 - g.loc.x as f64) * k.0,
            src.loc.y + (pivot.1 - g.loc.y as f64) * k.1,
        );
        // the texture is taken to be as large as the part of it the element reaches
        let tex = (src.loc.x + src.size.w, src.loc.y + src.size.h);
        let (s, c) = angle.sin_cos();
        let f = |a: f64| a as f32;
        let uniforms = vec![
            Uniform::new("texsize", (f(tex.0), f(tex.1))),
            Uniform::new("k", (f(k.0), f(k.1))),
            Uniform::new("bc", (f(bc.0), f(bc.1))),
            Uniform::new("lo", (f(src.loc.x), f(src.loc.y))),
            Uniform::new("hi", (f(src.loc.x + src.size.w), f(src.loc.y + src.size.h))),
            Uniform::new("rot", (f(c), f(s))),
        ];
        Rotated {
            inner,
            program,
            geo,
            src: ssrc,
            commit: CommitCounter::from(frame_no),
            uniforms,
        }
    }
}

impl<E: Element> Element for Rotated<E> {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.src
    }
    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geo
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn damage_since(&self, _scale: Scale<f64>, _commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        DamageSet::from_slice(&[Rectangle::from_size(self.geo.size)])
    }
    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::default()
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<E: RenderElement<GlesRenderer>> RenderElement<GlesRenderer> for Rotated<E> {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.override_default_tex_program(self.program.clone(), self.uniforms.clone());
        let r = self.inner.draw(frame, src, dst, damage, &[]);
        frame.clear_tex_program_override();
        r
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

/// A filled rectangle `size` px big, centred on `centre`, turned by `angle` (screen px).
pub fn rect_element(
    program: &GlesPixelProgram,
    centre: (f64, f64),
    size: (f64, f64),
    angle: f64,
    color: [f32; 4],
) -> PixelShaderElement {
    let (x0, y0, x1, y1) = rotated_bbox(
        (centre.0 - size.0 * 0.5, centre.1 - size.1 * 0.5, centre.0 + size.0 * 0.5, centre.1 + size.1 * 0.5),
        centre,
        angle,
    );
    let (bx0, by0) = (x0.floor() as i32 - 1, y0.floor() as i32 - 1);
    let area = Rectangle::<i32, Logical>::new(
        (bx0, by0).into(),
        (x1.ceil() as i32 + 1 - bx0, y1.ceil() as i32 + 1 - by0).into(),
    );
    let (s, c) = angle.sin_cos();
    PixelShaderElement::new(
        program.clone(),
        area,
        None,
        1.0,
        vec![
            Uniform::new("half_size", (size.0 as f32 * 0.5, size.1 as f32 * 0.5)),
            Uniform::new("rot", (c as f32, s as f32)),
            Uniform::new("color", (color[0], color[1], color[2], color[3])),
        ],
        Kind::Unspecified,
    )
}

/// The border of a rotated window: a ring around `size` (px), turned by `angle`,
/// drawn on a canvas that covers the rotated bounding box (centred on `pivot`).
pub fn border_element(
    program: &GlesPixelProgram,
    pivot: (f64, f64),
    size: (f64, f64),
    bw: f64,
    angle: f64,
    color: [f32; 4],
) -> PixelShaderElement {
    let (x0, y0, x1, y1) = rotated_bbox(
        (pivot.0 - size.0 * 0.5 - bw, pivot.1 - size.1 * 0.5 - bw, pivot.0 + size.0 * 0.5 + bw, pivot.1 + size.1 * 0.5 + bw),
        pivot,
        angle,
    );
    let (bx0, by0) = (x0.floor() as i32 - 1, y0.floor() as i32 - 1);
    let area = Rectangle::<i32, Logical>::new(
        (bx0, by0).into(),
        (x1.ceil() as i32 + 1 - bx0, y1.ceil() as i32 + 1 - by0).into(),
    );
    let (s, c) = angle.sin_cos();
    PixelShaderElement::new(
        program.clone(),
        area,
        None,
        1.0,
        vec![
            Uniform::new("half_size", (size.0 as f32 * 0.5, size.1 as f32 * 0.5)),
            Uniform::new("bw", bw as f32),
            Uniform::new("rot", (c as f32, s as f32)),
            Uniform::new("color", (color[0], color[1], color[2], color[3])),
        ],
        Kind::Unspecified,
    )
}

impl Ferro {
    /// Centre of a window in world coordinates.
    /// Turned by something other than a quarter turn: its halo is a turned ring of its own.
    pub fn tilted(&self, w: &Window) -> bool {
        let q = std::f64::consts::FRAC_PI_2;
        let a = wd(w).angle.get().rem_euclid(q);
        a.min(q - a) > 1e-3
    }

    pub fn window_centre(&self, w: &Window) -> Option<(f64, f64)> {
        let g = self.space.element_geometry(w)?;
        Some((g.loc.x as f64 + g.size.w as f64 * 0.5, g.loc.y as f64 + g.size.h as f64 * 0.5))
    }

    /// Where a world point lies in the window's own, unrotated layout.
    pub fn to_window_space(&self, w: &Window, p: Point<f64, Logical>) -> Point<f64, Logical> {
        let a = wd(w).angle.get();
        if a == 0.0 {
            return p;
        }
        match self.window_centre(w) {
            Some(c) => unrotate((p.x, p.y), c, a).into(),
            None => p,
        }
    }

    /// The window under a world point (rotation aware), with the point in its own layout.
    pub fn window_under(&self, p: Point<f64, Logical>) -> Option<(Window, Point<f64, Logical>)> {
        for w in self.space.elements().rev() {
            let q = self.to_window_space(w, p);
            let Some(loc) = self.space.element_location(w) else { continue };
            let Some(g) = self.space.element_geometry(w) else { continue };
            // quick reject by the (possibly rotated) bounding box
            let _ = g;
            if w.is_in_input_region(&(q - (loc - w.geometry().loc).to_f64())) {
                return Some((w.clone(), q));
            }
        }
        None
    }

    /// World bounding box of a window, turned by its angle: (x0, y0, x1, y1).
    pub fn rotated_world_rect(&self, w: &Window) -> Option<(f64, f64, f64, f64)> {
        let g = self.space.element_geometry(w)?;
        let r = (
            g.loc.x as f64,
            g.loc.y as f64,
            (g.loc.x + g.size.w) as f64,
            (g.loc.y + g.size.h) as f64,
        );
        let a = wd(w).angle.get();
        if a == 0.0 {
            return Some(r);
        }
        Some(rotated_bbox(r, self.window_centre(w)?, a))
    }

    pub fn rotate_by(&mut self, w: &Window, delta: f64) {
        let d = wd(w);
        let a = (d.angle.get() + delta).rem_euclid(std::f64::consts::TAU);
        d.angle.set(if a.abs() < 1e-9 || (a - std::f64::consts::TAU).abs() < 1e-9 { 0.0 } else { a });
    }

    /// Alt+Ctrl+wheel or the rotate keys: turn the focused window by `steps` x ROTATE_STEP_DEG.
    /// Turn `w` to `angle`. When the camera is locked on `w` it turns the opposite way
    /// by the same amount, so the window keeps its look on screen and the world swings.
    pub fn turn_window(&mut self, w: &Window, angle: f64) {
        let tau = std::f64::consts::TAU;
        let old = wd(w).angle.get();
        let new = angle.rem_euclid(tau);
        let d = (new - old + std::f64::consts::PI).rem_euclid(tau) - std::f64::consts::PI;
        wd(w).angle.set(new);
        if self.is_camera_locked_to(w) {
            let cam = &mut self.cams[self.cur_group];
            cam.cur.angle -= d;
            cam.goal.angle -= d;
        }
    }

    pub fn rotate_focused(&mut self, steps: f64) {
        if let Some(w) = self.focused_window() {
            let a = wd(&w).angle.get() + steps * ROTATE_STEP_DEG.to_radians();
            let a = if steps.abs() > 0.0 { snap(a) } else { a };
            self.turn_window(&w, a);
        }
    }

    pub fn reset_rotation(&mut self) {
        if let Some(w) = self.focused_window() {
            self.turn_window(&w, 0.0);
        }
    }

    /// Turn the whole view (every window at once) about the middle of the screen.
    pub fn rotate_camera(&mut self, steps: f64) {
        let cam = &mut self.cams[self.cur_group];
        cam.goal.angle = snap(cam.goal.angle + steps * ROTATE_STEP_DEG.to_radians());
    }

    pub fn reset_camera_angle(&mut self) {
        self.cams[self.cur_group].goal.angle = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, PI};

    #[test]
    fn quarter_turn_swaps_the_box() {
        let b = rotated_bbox((0.0, 0.0, 200.0, 100.0), (100.0, 50.0), FRAC_PI_2);
        assert!((b.2 - b.0 - 100.0).abs() < 1e-9 && (b.3 - b.1 - 200.0).abs() < 1e-9);
        // the centre stays put
        assert!(((b.0 + b.2) * 0.5 - 100.0).abs() < 1e-9);
    }

    #[test]
    fn unrotate_is_the_inverse() {
        for a in [0.3, 1.0, PI, 4.0] {
            let c = (50.0, 20.0);
            let p = (80.0, 90.0);
            // rotate p forward by hand, then undo it
            let (s, co) = a.sin_cos();
            let (dx, dy) = (p.0 - c.0, p.1 - c.1);
            let fwd = (c.0 + co * dx - s * dy, c.1 + s * dx + co * dy);
            let back = unrotate(fwd, c, a);
            assert!((back.0 - p.0).abs() < 1e-9 && (back.1 - p.1).abs() < 1e-9);
        }
    }

    #[test]
    fn snaps_near_right_angles_only() {
        assert_eq!(snap(FRAC_PI_2 + 0.02), FRAC_PI_2);
        assert_eq!(snap(0.01), 0.0);
        assert!((snap(0.5) - 0.5).abs() < 1e-12);
    }
}
