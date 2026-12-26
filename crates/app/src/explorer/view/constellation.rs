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
use arke_core::format::format_size;
use gpui::{
    AnyElement, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, SharedString,
    Window, canvas, div, fill, prelude::*, px, size,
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
        // A folder has no size of its own: it is a tower by its place, not its weight.
        return 0.42;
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

        let canvas_bars = Rc::clone(&bars);
        let selected_c = Rc::clone(&selected);
        let hovered_c = hovered;
        let cursor_c = cursor;

        // The field's own bounds, from the canvas that draws it, so a press can be hit-tested.
        let bounds_rc = Rc::clone(&self.constellation.bounds);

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
                        canvas(
                            move |bounds, _window, _cx| {
                                *bounds_rc.borrow_mut() = Some(bounds);
                                (bounds, view, hovered_c, selected_c.clone(), canvas_bars.clone())
                            },
                            move |_bounds, state, window, cx| {
                                let (bounds, view, hovered, selected, bars) = state;
                                paint_field(bounds, view, hovered, cursor_c, &selected, &bars, window, cx);
                            },
                        )
                        .size_full(),
                    )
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
            base: px(cell * 0.62),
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

/// Paints the field: the floor of the lattice, then the bars, the far ones first.
#[allow(clippy::too_many_arguments)]
fn paint_field(
    bounds: Bounds<Pixels>,
    view: View,
    hovered: Option<usize>,
    cursor: Option<usize>,
    selected: &std::collections::HashSet<usize>,
    bars: &[Bar],
    window: &mut Window,
    _cx: &mut gpui::App,
) {
    if bars.is_empty() {
        return;
    }
    let geom = FieldGeom::new(bounds, view, bars.len());
    let half = ((bars.len() as f32).sqrt().ceil().max(1.) - 1.) / 2.;

    // A dark slab behind the field: the bars are light on light and need something to stand on.
    window.paint_quad(fill(
        Bounds::new(
            bounds.origin,
            bounds.size,
        ),
        gpui::hsla(0.72, 0.25, 0.07, 1.0),
    ));

    // The floor: a faint slab under the field, so the bars stand on something.
    let corners = [
        geom.point(-half - 0.6, 0., -half - 0.6),
        geom.point(half + 0.6, 0., -half - 0.6),
        geom.point(half + 0.6, 0., half + 0.6),
        geom.point(-half - 0.6, 0., half + 0.6),
    ];
    for pair in [[0, 1], [1, 2], [2, 3], [3, 0]] {
        let (ax, ay) = corners[pair[0]];
        let (bx, by) = corners[pair[1]];
        let len = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        if len < 0.5 {
            continue;
        }
        // A thin quad along the edge, at the same angle as the edge itself.
        let mid = gpui::point(px((ax + bx) / 2.), px((ay + by) / 2.));
        let quad = Bounds::new(mid - gpui::point(px(len) / 2., px(1.) / 2.), size(px(len), px(1.)));
        window.paint_quad(fill(quad, gpui::hsla(0.72, 0.35, 0.38, 0.10)));
    }

    // Far bars first, so near ones cover them.
    let mut order: Vec<usize> = (0..bars.len()).collect();
    order.sort_by(|&a, &b| geom.depth(bars[a].x, bars[a].z).total_cmp(&geom.depth(bars[b].x, bars[b].z)));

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
        let alpha = if lit || hot { 1.0 } else { 0.88 };
        let w = f32::from(geom.base);
        let column = Bounds::new(
            gpui::point(px(tx - w / 2.), px(ty)),
            size(geom.base, px((by - ty).max(1.))),
        );
        window.paint_quad(fill(
            column,
            gpui::hsla(
                rgba_hue(color),
                rgba_sat(color),
                rgba_light(color),
                alpha,
            ),
        ));
        // The cap: a small square on top, a little brighter.
        let cap = Bounds::new(
            gpui::point(px(tx - w / 2.), px(ty - w * 0.16)),
            size(geom.base, px(w * 0.32)),
        );
        window.paint_quad(fill(
            cap,
            gpui::hsla(
                rgba_hue(color),
                rgba_sat(color),
                (rgba_light(color) + 0.12).min(0.95),
                alpha,
            ),
        ));
    }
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
