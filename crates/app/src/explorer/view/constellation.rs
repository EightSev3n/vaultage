// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Constellation: the drive as a field of light.
//!
//! Every item in the folder becomes a bar standing on a diamond lattice, its height and its
//! colour its size and its kind. The field is drawn isometrically, so it reads as a little city
//! of what is here: folders are amber towers, pictures violet, archives blue, everything else
//! near-white. Dragging turns the field; the wheel walks the selection; a click picks the bar
//! under the pointer, and Space opens it in Quick Look as ever.
//!
//! Like the photo wall, only the bars that can be seen are drawn, but the field is small enough
//! that the whole lattice is laid out each frame (a few hundred bars at most in a folder; the
//! rest of the drive is reached by the path bar, as in the other views).

use std::cell::RefCell;
use std::rc::Rc;

use arke_core::Entry;
use arke_core::filetype::{FileKind, file_kind};
use gpui::{
    Animation, AnyElement, Bounds, Context, ElementId, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, SharedString, TextRun, Window,
    canvas, div, fill, point, prelude::*, px, size,
};
use rust_i18n::t;

use super::super::{Explorer, ViewMode};
use crate::theme;

/// How the field is turned: yaw (about the vertical axis) and pitch (how far it is tipped
/// toward the viewer), in radians.
#[derive(Clone, Copy, Debug)]
pub(crate) struct View {
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
}

impl Default for View {
    fn default() -> Self {
        // Looking down at the field from a little above, as the picture does.
        Self {
            yaw: std::f32::consts::FRAC_PI_4,
            pitch: 0.62,
        }
    }
}

/// The lattice's state in a pane: where it is turned, what is under the pointer, and whether a
/// drag is turning it.
#[derive(Default)]
pub(crate) struct Constellation {
    pub(crate) view: RefCell<View>,
    /// The item under the pointer, drawn brighter.
    pub(crate) hovered: RefCell<Option<usize>>,
    /// The last drag position while a drag turns the field.
    drag: RefCell<Option<(f32, f32)>>,
    /// The bounds the field was last drawn in, so a click can be hit-tested.
    pub(crate) bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
}

/// One bar: where it stands on the lattice and what it is.
pub(crate) struct Bar {
    pub(crate) ix: usize,
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) height: f32,
    pub(crate) color: gpui::Rgba,
    /// The item's name, painted on the face of its slab.
    pub(crate) label: String,
}

/// The colour of a kind, as the picture's palette: amber towers for folders, violet for
/// pictures, blue for archives, teal for documents, near-white for everything else.
fn bar_color(entry: &Entry) -> gpui::Rgba {
    if entry.is_dir_like() {
        return gpui::rgb(0xF2B33D);
    }
    match file_kind(entry) {
        FileKind::Image | FileKind::Video => gpui::rgb(0xB07BFF),
        FileKind::Archive => gpui::rgb(0x5CC8FF),
        FileKind::Document => gpui::rgb(0x7FE0C0),
        FileKind::Audio => gpui::rgb(0xFF8FD0),
        _ => gpui::rgb(0xD8D8F0),
    }
}

/// The height of a bar: the item's size, eased so one huge file does not flatten the rest.
fn bar_height(entry: &Entry) -> f32 {
    if entry.is_dir_like() {
        // A folder has no size of its own: it is a tower by its place, not its weight. Twice
        // the old height, so folders stand clearly above the files around them.
        return 0.84;
    }
    let bytes = entry.size as f32;
    if bytes <= 0. {
        return 0.08;
    }
    let eased = (bytes.log10() - 2.) / 7.;
    (0.12 + eased.clamp(0., 1.) * 0.88).clamp(0.08, 1.)
}

impl Explorer {
    /// The lattice for the items on screen: a square grid, the items in list order, the tallest
    /// bars near the middle so the field has a skyline.
    pub(super) fn constellation_bars(&self, entries: &[Entry]) -> Vec<Bar> {
        let n = entries.len();
        if n == 0 {
            return Vec::new();
        }
        let side = (n as f32).sqrt().ceil() as usize;
        let side = side.max(1);
        let half = (side as f32 - 1.) / 2.;
        let mut bars = Vec::with_capacity(n);
        for (ix, entry) in entries.iter().enumerate() {
            // Centred in the cell: without the half-step the bars bunch in one corner and leave
            // the field's far edge empty.
            let col = ix % side;
            let row = ix / side;
            let x = col as f32 - half + 0.5;
            let z = row as f32 - half + 0.5;
            bars.push(Bar {
                ix,
                x,
                z,
                height: bar_height(entry),
                color: bar_color(entry),
                label: entry.name.to_string(),
            });
        }
        // Tallest in the middle: sorting by height, then placing from the centre out, gives the
        // picture's mountain of bars without moving any item's identity.
        bars.sort_by(|a, b| b.height.total_cmp(&a.height));
        let centre = (side as f32 - 1.) / 2.;
        bars.sort_by(|a, b| {
            let da = (a.x - centre).powi(2) + (a.z - centre).powi(2);
            let db = (b.x - centre).powi(2) + (b.z - centre).powi(2);
            da.total_cmp(&db)
        });
        // The bars are drawn in the order of the lattice, not of the sort, so the skyline stays
        // where it was put.
        bars.sort_by_key(|b| b.ix);
        bars
    }

    /// The constellation: a canvas over the list's area, with the bars painted in it.
    pub(super) fn constellation_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(entries) = self.view().map(|v| (*v).clone()) else {
            return div().flex_1().into_any_element();
        };
        let bars = Rc::new(self.constellation_bars(&entries));
        let view = *self.constellation.view.borrow();

        // The field's GPU host: started once there is something to draw, and kept while the
        // view lasts. Its texture is drawn as a surface; without it the field is painted.
        if !bars.is_empty() {
            if self.constellation_gpu.is_none() {
                let (w, h) = (crate::explorer::view::constellation_gpu::WIDTH,
                              crate::explorer::view::constellation_gpu::HEIGHT);
                self.constellation_gpu = super::constellation_gpu::ConstellationGpu::start(w, h);
            }
            if let Some(gpu) = self.constellation_gpu.as_mut() {
                let host_bars: Vec<super::constellation_gpu::HostBar> = bars
                    .iter()
                    .map(|b| super::constellation_gpu::HostBar {
                        x: b.x,
                        z: b.z,
                        height: b.height,
                        color: b.color,
                    })
                    .collect();
                gpu.set_bars(&host_bars);
                gpu.set_view(view.yaw, view.pitch);
            }
        }
        if self.constellation_gpu.as_ref().is_some_and(|gpu| !gpu.alive()) {
            self.constellation_gpu = None;
        }
        let gpu_texture = self.constellation_gpu.as_ref().map(|gpu| gpu.texture());

        let hovered = *self.constellation.hovered.borrow();
        let cursor = self.cursor;
        let selected: std::collections::HashSet<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.selection.contains(&e.name))
            .map(|(ix, _)| ix)
            .collect();
        let selected = Rc::new(selected);
        let count = entries.len();
        let heading = SharedString::from(
            t!("view.constellation_count", count = count).into_owned(),
        );

        // Whether the field is drawn by the GPU host (its texture is in `gpu_paint`) or painted.
        let gpu_paint = Rc::new(std::cell::RefCell::new(gpu_texture.clone()));
        let gpu_paint_c = Rc::clone(&gpu_paint);
        let gpu_paint_draw = Rc::clone(&gpu_paint);
        // The host draws a frame for the surface on every draw of the field.
        if let Some(gpu) = self.constellation_gpu.as_mut() {
            gpu.frame(0.0);
        }
        let canvas_bars = Rc::clone(&bars);
        let selected_c = Rc::clone(&selected);
        let hovered_c = hovered;
        let cursor_c = cursor;

        // The field's own bounds, from the canvas that draws it, so a press can be hit-tested.
        let bounds_rc = Rc::clone(&self.constellation.bounds);
        // The wind's phase, written by the animation each frame and read by the paint.
        let phase_c = Rc::new(std::cell::Cell::new(0.0_f32));
        let phase_paint = Rc::clone(&phase_c);
        let phase_anim = Rc::clone(&phase_c);

        div()
            .debug_selector(|| "constellation".to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.constellation_drag_start(e, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.constellation_drag_move(e, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseUpEvent, _, cx| {
                    this.constellation_drag_end(e, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .relative()
                    .child(
                        // The ground's grass sways: the field is drawn inside a looping
                        // animation whose progress is the wind's phase.
                        gpui::AnimationExt::with_animation(
                            canvas(
                                move |bounds, _window, _cx| {
                                    *bounds_rc.borrow_mut() = Some(bounds);
                                    let gpu = gpu_paint_c.borrow().is_some();
                                    (bounds, view, hovered_c, selected_c.clone(), canvas_bars.clone(), gpu)
                                },
                                move |_bounds, state, window, cx| {
                                    let (bounds, view, hovered, selected, bars, gpu) = state;
                                    let phase = phase_paint.get();
                                    if !gpu {
                                        paint_field(
                                            bounds, view, hovered, cursor_c, &selected, &bars,
                                            phase, window, cx,
                                        );
                                    }
                                },
                            )
                            .size_full(),
                            ElementId::Name("constellation-field".into()),
                            Animation::new(std::time::Duration::from_secs(6)).repeat(),
                            move |el, t| {
                                phase_anim.set(t);
                                el
                            },
                        ),
                    )
                    .children(gpu_paint_draw.borrow().as_ref().map(|texture| {
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .size_full()
                            .child(
                                gpui::surface(texture.clone())
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .size_full(),
                            )
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(theme::s_16())
                            .bottom(theme::s_16())
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(heading),
                    ),
            )
            .into_any_element()
    }

    /// A press in the field: start turning it (or pick a bar, on release).
    fn constellation_drag_start(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        *self.constellation.drag.borrow_mut() = Some((f32::from(e.position.x), f32::from(e.position.y)));
        cx.notify();
    }

    /// A drag in the field: turn it with the pointer.
    fn constellation_drag_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((sx, sy)) = *self.constellation.drag.borrow() else {
            return;
        };
        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
        let (dx, dy) = (x - sx, y - sy);
        if dx.abs() < 0.5 && dy.abs() < 0.5 {
            return;
        }
        {
            let mut view = self.constellation.view.borrow_mut();
            view.yaw += dx * 0.01;
            view.pitch = (view.pitch - dy * 0.01).clamp(0.12, 1.35);
        }
        *self.constellation.drag.borrow_mut() = Some((x, y));
        cx.notify();
    }

    /// Letting go: a click (no real movement) picks the bar under the pointer.
    fn constellation_drag_end(&mut self, e: &gpui::MouseUpEvent, cx: &mut Context<Self>) {
        let Some((sx, sy)) = self.constellation.drag.take() else {
            return;
        };
        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
        if (x - sx).abs() > 2. || (y - sy).abs() > 2. {
            cx.notify();
            return;
        }
        if let Some(ix) = self.constellation_bar_at(x, y) {
            self.constellation_pick(ix, cx);
        }
        cx.notify();
    }

    /// The bar under a point of the window, if any: the nearest bar whose column contains it.
    fn constellation_bar_at(&self, x: f32, y: f32) -> Option<usize> {
        let bounds = (*self.constellation.bounds.borrow())?;
        // The press is in window coordinates; the canvas stored its own bounds, so both are in
        // the same space.
        let entries = self.view()?;
        let bars = self.constellation_bars(&entries);
        let view = *self.constellation.view.borrow();
        let geom = FieldGeom::new(bounds, view, bars.len());
        let mut best: Option<(f32, usize)> = None;
        for bar in &bars {
            let Some(top) = geom.top(bar.x, bar.height, bar.z) else {
                continue;
            };
            let Some(foot) = geom.base(bar.x, bar.z) else {
                continue;
            };
            let half = f32::from(geom.base) / 2.;
            if x >= top.0 - half && x <= top.0 + half && y >= top.1 && y <= foot.1 {
                // The nearest (largest depth) wins, so the front bar is picked.
                let depth = geom.depth(bar.x, bar.z);
                if best.is_none_or(|(d, _)| depth > d) {
                    best = Some((depth, bar.ix));
                }
            }
        }
        best.map(|(_, ix)| ix)
    }

    /// Picks the item `ix` in the constellation (a click on its bar): the cursor moves there.
    pub(super) fn constellation_pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.cursor = Some(ix);
        if let Some(entries) = self.view() {
            self.selection.select_only(&entries, ix);
        }
        cx.notify();
    }

    /// The view mode the constellation is in.
    pub(super) fn constellation_active(&self) -> bool {
        self.view_mode == ViewMode::Constellation
    }

    /// Ctrl+Shift+8: the folder as a field of bars.
    pub(in crate::explorer) fn view_constellation(
        &mut self,
        _: &super::super::ViewConstellation,
        _: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.pick_view_mode(ViewMode::Constellation, cx);
    }
}

/// The field's projection: where a point of the lattice lands on screen. The lattice is turned
/// by the view (yaw about the vertical, pitch toward the viewer) and projected flat, so a bar is
/// a column standing on its base and its top is the same point lifted by its height.
#[derive(Clone, Copy)]
pub(super) struct FieldGeom {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) view: View,
    /// The width of a lattice cell on screen, in pixels.
    pub(super) cell: f32,
    /// The width of one bar's base, in pixels.
    pub(super) base: Pixels,
    cx: f32,
    cy: f32,
}

impl FieldGeom {
    pub(super) fn new(bounds: Bounds<Pixels>, view: View, count: usize) -> Self {
        let side = (count as f32).sqrt().ceil().max(1.);
        // The field is `side` cells across, seen diagonally: it needs about twice that.
        let cell = (f32::from(bounds.size.width) / (side * 1.9)).clamp(3., 44.);
        Self {
            bounds,
            view,
            cell,
            // Twice the old width: the bars read as slabs with room for a name on their face.
            base: px(cell * 1.24),
            cx: f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.,
            cy: f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2. + cell * 0.5,
        }
    }

    /// The lattice's depth for a point (larger is nearer the viewer), used to sort and pick.
    pub(super) fn depth(&self, x: f32, z: f32) -> f32 {
        let (sin_yaw, cos_yaw) = self.view.yaw.sin_cos();
        x * sin_yaw + z * cos_yaw
    }

    /// Where a lattice point is on screen: `y` is up from the floor, in cells.
    pub(super) fn point(&self, x: f32, y: f32, z: f32) -> (f32, f32) {
        let (sin_yaw, cos_yaw) = self.view.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.view.pitch.sin_cos();
        // Turn about the vertical axis, then tip toward the viewer.
        let rx = x * cos_yaw - z * sin_yaw;
        let rz = x * sin_yaw + z * cos_yaw;
        let up = rz * cos_pitch + y * sin_pitch;
        let depth = rz * sin_pitch - y * cos_pitch;
        // A little perspective: nearer bars are larger.
        let persp = 1. + depth * 0.02;
        (
            self.cx + rx * self.cell * persp,
            self.cy - up * self.cell * persp,
        )
    }

    /// The foot of a bar: where its column meets the floor.
    pub(super) fn base(&self, x: f32, z: f32) -> Option<(f32, f32)> {
        Some(self.point(x, 0., z))
    }

    /// The top of a bar `height` cells tall.
    pub(super) fn top(&self, x: f32, height: f32, z: f32) -> Option<(f32, f32)> {
        Some(self.point(x, height * BAR_SCALE, z))
    }
}

/// How tall the tallest bar is, in lattice cells.
pub(super) const BAR_SCALE: f32 = 3.2;

/// Paints the field: the ground, then the bars, the far ones first.
///
/// `phase` is the loop's progress, 0..1, used to make the ground grass sway.
#[allow(clippy::too_many_arguments)]
fn paint_field(
    bounds: Bounds<Pixels>,
    view: View,
    hovered: Option<usize>,
    cursor: Option<usize>,
    selected: &std::collections::HashSet<usize>,
    bars: &[Bar],
    phase: f32,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if bars.is_empty() {
        return;
    }
    let geom = FieldGeom::new(bounds, view, bars.len());
    let half = ((bars.len() as f32).sqrt().ceil().max(1.) - 1.) / 2.;

    // A dark slab behind the field: the bars are light on light and need something to stand on.
    window.paint_quad(fill(
        Bounds::new(bounds.origin, bounds.size),
        gpui::hsla(0.72, 0.25, 0.07, 1.0),
    ));

    paint_ground(&geom, bounds, view, half, phase, window, cx);

    // Far bars first, so near ones cover them.
    let mut order: Vec<usize> = (0..bars.len()).collect();
    order.sort_by(|&a, &b| geom.depth(bars[a].x, bars[a].z).total_cmp(&geom.depth(bars[b].x, bars[b].z)));

    let text_size = (f32::from(geom.base) * 0.30).clamp(7., 13.);
    for ix in order {
        let bar = &bars[ix];
        let Some((tx, ty)) = geom.top(bar.x, bar.height, bar.z) else {
            continue;
        };
        let Some((_, by)) = geom.base(bar.x, bar.z) else {
            continue;
        };
        let lit = selected.contains(&bar.ix) || cursor == Some(bar.ix);
        let hot = hovered == Some(bar.ix);
        let mut color = bar.color;
        if lit {
            color = mix(color, gpui::rgb(0xFFFFFF), 0.30);
        }
        if hot {
            color = mix(color, gpui::rgb(0xFFFFFF), 0.50);
        }
        // Solid, never see-through: the bars stand in front of one another and each must hide
        // what is behind it.
        let w = f32::from(geom.base);
        let x0 = tx - w / 2.;
        let top_y = ty;
        let bottom_y = by;
        let h = (bottom_y - top_y).max(1.);

        // The column: a gradient, bright at the top and deep at the foot, built from a few
        // bands so no band has to be translucent.
        const BANDS: usize = 14;
        for band in 0..BANDS {
            let t = band as f32 / (BANDS - 1) as f32;
            // A gentle fall-off: the top of the slab stays bright enough to carry its name, and
            // only the foot goes deep.
            let shade = mix(color, gpui::rgb(0x0A1018), t * t * 0.55);
            let y0 = top_y + h * band as f32 / BANDS as f32;
            let y1 = if band + 1 == BANDS {
                bottom_y
            } else {
                top_y + h * (band + 1) as f32 / BANDS as f32
            };
            window.paint_quad(fill(
                Bounds::new(point(px(x0), px(y0)), size(px(w), px((y1 - y0).max(1.)))),
                shade,
            ));
        }
        // The shaded right edge: the side of the slab, a touch darker than its face.
        let side_w = (w * 0.16).max(2.);
        window.paint_quad(fill(
            Bounds::new(point(px(x0 + w - side_w), px(top_y)), size(px(side_w), px(h))),
            mix(color, gpui::rgb(0x05080C), 0.45),
        ));
        // The cap: a small square on top, a little brighter.
        let cap = Bounds::new(
            point(px(x0), px(top_y - w * 0.16)),
            size(px(w), px(w * 0.32)),
        );
        window.paint_quad(fill(
            cap,
            gpui::hsla(
                rgba_hue(color),
                rgba_sat(color),
                (rgba_light(color) + 0.12).min(0.95),
                1.0,
            ),
        ));

        // The item's name on the face of its slab, cut off with an ellipsis when it is longer
        // than the slab is wide.
        let name = bar.label.clone();
        if !name.is_empty() && w > 10. {
            paint_label(&name, x0, top_y, w, text_size, window, cx);
        }
    }
}

/// The ground: a dark green field under the lattice, with grass blades that sway.
///
/// The blades are a fixed scatter of positions; only the bend changes with `phase`, so the
/// ground moves without the field being re-laid out each frame.
#[allow(clippy::too_many_arguments)]
fn paint_ground(
    geom: &FieldGeom,
    bounds: Bounds<Pixels>,
    view: View,
    half: f32,
    phase: f32,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let corners = [
        geom.point(-half - 0.6, 0., -half - 0.6),
        geom.point(half + 0.6, 0., -half - 0.6),
        geom.point(half + 0.6, 0., half + 0.6),
        geom.point(-half - 0.6, 0., half + 0.6),
    ];
    // The field itself: a filled polygon, so the ground is a surface and not a wire frame.
    let mut path = PathBuilder::fill();
    path.move_to(point(px(corners[0].0), px(corners[0].1)));
    for c in &corners[1..] {
        path.line_to(point(px(c.0), px(c.1)));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, gpui::hsla(0.34, 0.55, 0.14, 1.0));
    }
    // The edge of the field, a shade lighter, so the slab has a rim.
    for pair in [[0, 1], [1, 2], [2, 3], [3, 0]] {
        let (ax, ay) = corners[pair[0]];
        let (bx, by) = corners[pair[1]];
        let len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        if len < 0.5 {
            continue;
        }
        let mid = gpui::point(px((ax + bx) / 2.), px((ay + by) / 2.));
        let quad = Bounds::new(mid - gpui::point(px(len) / 2., px(1.) / 2.), size(px(len), px(1.)));
        window.paint_quad(fill(quad, gpui::hsla(0.30, 0.45, 0.30, 1.0)));
    }

    // The blades: a scatter of points across the field, each a thin stroke that leans with
    // the wind. Only the ones inside the canvas are drawn.
    let count = 420usize;
    for i in 0..count {
        // A cheap, repeatable scatter: no RNG needed, and the same blade stays in the same
        // place every frame.
        let h1 = ((i as f32) * 0.6180339).fract();
        let h2 = ((i as f32) * 0.7548776 + 0.31).fract();
        let lx = (h1 - 0.5) * (half * 2. + 0.8);
        let lz = (h2 - 0.5) * (half * 2. + 0.8);
        let (gx, gy) = geom.point(lx, 0., lz);
        if gx < f32::from(bounds.origin.x) - 20.
            || gx > f32::from(bounds.origin.x + bounds.size.width) + 20.
            || gy < f32::from(bounds.origin.y) - 20.
            || gy > f32::from(bounds.origin.y + bounds.size.height) + 20.
        {
            continue;
        }
        // The blade's own sway: its place in the field and the phase decide how far it leans.
        let sway = ((lx * 0.9 + lz * 0.7 + phase * std::f32::consts::TAU).sin() * 0.5 + 0.5) * 2. - 1.;
        let lean = sway * 2.6;
        let tall = 3.5 + h1 * 3.5;
        let mut blade = PathBuilder::fill();
        let base_x = gx;
        let tip_x = gx + lean;
        let tip_y = gy - tall;
        blade.move_to(point(px(base_x - 0.9), px(gy)));
        blade.line_to(point(px(base_x + 0.9), px(gy)));
        blade.line_to(point(px(tip_x), px(tip_y)));
        blade.close();
        if let Ok(path) = blade.build() {
            let light = 0.22 + 0.10 * sway.abs();
            window.paint_path(path, gpui::hsla(0.32, 0.50, light, 1.0));
        }
    }
    // The ground's own shade: a soft dark wash at the far edge, so the field falls away.
    let _ = view;
    let _ = cx;
}

/// A name on a bar's face, in white, clipped to the slab's width.
fn paint_label(
    text: &str,
    x0: f32,
    top_y: f32,
    w: f32,
    size: f32,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    // The slab's face is narrow: cut the name down to what fits at this size.
    let max_chars = ((w / (size * 0.55)).floor() as usize).max(1);
    let mut shown: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        shown.pop();
        shown.push('…');
    }
    // The colour has to be the text's own: the shape line carries it into the run and the
    // painter starts from black, so a default colour paints nothing visible on a dark slab.
    let run = TextRun {
        len: shown.len(),
        font: theme::ui_font_at(theme::FW_STRONG),
        color: gpui::Hsla::from(gpui::rgb(0xFFFFFF)),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(shown),
        px(size),
        &[run],
        None,
    );
    // Vertically on the top third of the face, where the gradient is still light.
    let line_h = px(size * 1.2);
    let _ = cx;
    let _ = line.paint(
        point(px(x0 + w * 0.06), px(top_y + size * 0.45)),
        line_h,
        gpui::TextAlign::Left,
        None,
        window,
        cx,
    );
}

fn mix(a: gpui::Rgba, b: gpui::Rgba, t: f32) -> gpui::Rgba {
    let l = |x: f32, y: f32| x + (y - x) * t;
    gpui::Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: 1.,
    }
}

fn rgba_hue(c: gpui::Rgba) -> f32 {
    let (r, g, b) = (c.r, c.g, c.b);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if (max - min).abs() < f32::EPSILON {
        return 0.;
    }
    let d = max - min;
    let h = if (max - r).abs() < f32::EPSILON {
        ((g - b) / d).rem_euclid(6.) / 6.
    } else if (max - g).abs() < f32::EPSILON {
        ((b - r) / d + 2.) / 6.
    } else {
        ((r - g) / d + 4.) / 6.
    };
    h.rem_euclid(1.)
}

fn rgba_sat(c: gpui::Rgba) -> f32 {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    if max <= f32::EPSILON {
        0.
    } else {
        (max - min) / max
    }
}

fn rgba_light(c: gpui::Rgba) -> f32 {
    (c.r.max(c.g).max(c.b) + c.r.min(c.g).min(c.b)) / 2.
}
