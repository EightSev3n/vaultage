// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Showcase: Quick Look taken to the whole window.
//!
//! Space opens Quick Look as a card over the list. **F** (or the button in its title bar) takes
//! that card to the full window instead, and the stage turns into a catalogue plate: the item's
//! own picture, page, frame or text sits in the middle of a lit stage, raised on a soft shadow,
//! while the kinds Arke has nothing to draw get a large stand-in for their icon, the name, the
//! type and the facts about the file, and a line saying how big it is against its neighbours.
//! Arrows still move the cursor and the plate follows; F or Esc comes back to the card.
//!
//! Nothing here reads the file again: every plate is built from the preview the card already
//! shows, so a showcase costs no more than a Quick Look.

use arke_core::Entry;
use arke_core::filetype::{FileKind, file_kind, known_kind};
use arke_core::format::{format_size, type_label};
use gpui::{AnyElement, SharedString, Window, div, prelude::*, px};
use rust_i18n::t;

use super::super::AppEvent;
use super::super::view::cells::typed_icon;
use super::pane::{PreviewEvent, PreviewPane, preview_icon};
use super::{Preview, PreviewBody};
use crate::a11y::A11yExt as _;
use crate::theme::{self, UiFont as _};

/// Kinds with a picture of their own to put on the plate: a photo, a PDF page, a slide deck, a
/// document's text, a video frame. The others get the catalogue plate.
pub(super) fn is_showcase_plate(preview: &Preview) -> bool {
    match &preview.body {
        PreviewBody::Image { .. } | PreviewBody::Pdf(_) | PreviewBody::Slides(_) => true,
        PreviewBody::Text { .. }
        | PreviewBody::Markdown(..)
        | PreviewBody::Document(_)
        | PreviewBody::Workbook(_)
        | PreviewBody::Archive(_)
        | PreviewBody::Folder { .. } => true,
        // A video plays in the card's own player; on the plate it keeps its frame.
        PreviewBody::Loading(since) => {
            since.elapsed() < super::LOADING_GRACE
                || super::quick_look::media_loading(&preview.path, &preview.entry)
        }
        _ => false,
    }
}

/// How the showcase sits in the window: the whole window, nothing of the list or the sidebar.
impl PreviewPane {
    /// The showcase: the whole window, with the item's plate in the middle and its name above.
    pub(in crate::explorer) fn render_showcase(
        &self,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> Option<AnyElement> {
        let leaving = match &self.props.look_leaving {
            _ if self.props.look_open && self.props.showcase => None,
            Some(id) => Some(id.clone()),
            None => return None,
        };
        let preview = self.preview.as_ref()?;
        let viewport = window.viewport_size();
        let card = div()
            .id("showcase")
            .debug_selector(|| "showcase".into())
            .a11y_lazy(gpui::Role::Application, || {
                preview.entry.name.to_string()
            })
            .w(viewport.width)
            .h(viewport.height)
            .relative()
            .flex()
            .flex_col()
            .bg(theme::stage())
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .overflow_hidden()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.showcase_header(preview, cx))
            .child(self.showcase_middle(preview, window, cx))
            .child(self.showcase_footer(preview, cx));

        if let Some(id) = leaving {
            return Some(
                gpui::deferred(
                    gpui::anchored()
                        .position(gpui::point(px(0.), px(0.)))
                        .child(gpui::AnimationExt::with_animation(
                            card,
                            id,
                            crate::motion::exit(),
                            |el, t| crate::motion::slide_out(el, t, 0., 0.),
                        )),
                )
                .with_priority(2)
                .into_any_element(),
            );
        }
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(0.), px(0.)))
                    .child(card),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// The showcase's top bar: the item's icon, its name and the line of facts under it, then the
    /// same actions the card's title bar carries, and the way back out.
    fn showcase_header(&self, preview: &Preview, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let name = SharedString::from(arke_core::tree::leaf(&preview.entry.name).to_owned());
        let is_dir = preview.entry.is_dir_like();
        div()
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .pl(theme::s_20())
            .pr(theme::s_12())
            .child(preview_icon(preview, theme::icon_lg()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("showcase-name")
                            .truncate()
                            .font_weight(theme::FW_STRONG)
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_subtle_raised())
                            .child(self.look_meta(preview)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_4())
                    .child(super::quick_look::open_button(
                        "showcase-open",
                        false,
                        cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.look_open(cx)),
                    ))
                    .when(!is_dir, |d| {
                        d.child(super::super::view::buttons::ghost_button(
                            "showcase-open-with",
                            crate::assets::Icon::OpenWith,
                            true,
                            t!("menu.choose_app"),
                            cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                                if let Some(path) = this.preview.as_ref().map(|p| p.path.clone()) {
                                    cx.emit(PreviewEvent::OpenWith(path));
                                }
                                cx.stop_propagation();
                            }),
                        ))
                    })
                    .when(self.props.search_mode, |d| {
                        d.child(super::super::ghost_button(
                            "showcase-reveal",
                            crate::assets::Icon::Folder,
                            true,
                            t!("menu.open_file_location"),
                            cx.listener(|this, _: &gpui::ClickEvent, _, _| {
                                if let Some(path) = this.preview.as_ref().map(|p| p.path.clone()) {
                                    let _ = this.events_tx.send(AppEvent::RevealPath(path));
                                }
                            }),
                        ))
                    })
                    .child(
                        div()
                            .w(px(1.))
                            .h(theme::s_16())
                            .mx(theme::s_4())
                            .bg(theme::line()),
                    )
                    .child(super::super::view::buttons::ghost_button_keyed(
                        "showcase-leave",
                        crate::assets::Icon::FullscreenExit,
                        true,
                        format!("{} (F)", t!("preview.showcase_leave")),
                        "F",
                        cx.listener(|_, _: &gpui::ClickEvent, _, cx| {
                            cx.emit(PreviewEvent::Showcase)
                        }),
                    ))
                    .child(super::super::view::buttons::ghost_button_keyed(
                        "showcase-close",
                        crate::assets::Icon::Close,
                        true,
                        format!("{} (Esc)", t!("toast.close")),
                        "Esc",
                        cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(PreviewEvent::CloseLook)),
                    )),
            )
    }

    /// The middle of the showcase: the plate, centered on the lit stage, with a soft shadow under
    /// it so it reads as a thing laid on the surface rather than a hole in the window.
    fn showcase_middle(
        &self,
        preview: &Preview,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let plate = if is_showcase_plate(preview) {
            self.showcase_plate(preview, window, cx)
        } else {
            self.showcase_catalogue(preview, cx)
        };
        div()
            .debug_selector(|| "showcase-stage".into())
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::stage())
            .child(plate)
    }

    /// The plate for kinds with a picture: the card's own body, but held to a comfortable size
    /// and raised on a shadow, so a small photo isn't stretched and a big one isn't pinned to the
    /// window's edges.
    fn showcase_plate(
        &self,
        preview: &Preview,
        window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let viewport = window.viewport_size();
        let pad = theme::s_24();
        let plate_w = (viewport.width - pad * 2.).max(px(1.));
        let plate_h = (viewport.height - theme::h_bar() - theme::h_ctx() - pad * 2.).max(px(1.));
        div()
            .id("showcase-plate")
            .w(plate_w)
            .h(plate_h)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::r_12())
            .shadow(theme::elev_3())
            .overflow_hidden()
            .child(self.quick_look_body(preview, window, cx))
            .into_any_element()
    }

    /// The catalogue plate: kinds Arke has nothing to draw a picture of get a large stand-in for
    /// their icon, the name, the type and the facts, and a line on how big the file is next to the
    /// rest of the folder.
    fn showcase_catalogue(&self, preview: &Preview, cx: &mut gpui::Context<Self>) -> AnyElement {
        let entry = &preview.entry;
        let kind = known_kind(&preview.path, entry);
        let ext = entry.extension();
        let facts = self.showcase_facts(entry);
        div()
            .id("showcase-catalogue")
            .debug_selector(|| "showcase-catalogue".into())
            .w(theme::scaled_px(520.))
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_24())
            .py(theme::s_32())
            .rounded(theme::r_12())
            .bg(theme::surface())
            .shadow(theme::elev_3())
            .child(
                div()
                    .mb(theme::s_12())
                    .child(typed_icon(kind, ext, theme::scaled_px(160.))),
            )
            .child(
                div()
                    .text_size(theme::fs_24())
                    .font_weight(theme::FW_STRONG)
                    .text_center()
                    .child(SharedString::from(
                        arke_core::tree::leaf(&entry.name).to_owned(),
                    )),
            )
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle_raised())
                    .child(type_label(entry)),
            )
            .children(facts.into_iter().map(|(label, value)| {
                div()
                    .w_full()
                    .flex()
                    .justify_between()
                    .gap(theme::s_12())
                    .text_size(theme::fs_12())
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::text_subtle_raised())
                            .child(label),
                    )
                    .child(div().min_w_0().truncate().text_color(theme::text()).child(value))
            }))
            .child(
                div()
                    .mt(theme::s_12())
                    .child(super::quick_look::open_button(
                        "showcase-catalogue-open",
                        true,
                        cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.look_open(cx)),
                    )),
            )
            .into_any_element()
    }

    /// What the catalogue plate lists under the type: the size, the times, and — for the kinds
    /// with something to count — what the file holds.
    fn showcase_facts(&self, entry: &Entry) -> Vec<(SharedString, SharedString)> {
        let mut facts = Vec::new();
        if !entry.is_dir_like() {
            facts.push((
                SharedString::from(t!("col.size").into_owned()),
                SharedString::from(format_size(entry.size)),
            ));
        }
        if let Some(time) = entry.modified {
            facts.push((
                SharedString::from(t!("col.modified").into_owned()),
                SharedString::from(self.services.shell.format_time(time)),
            ));
        }
        if let Some(time) = entry.created {
            facts.push((
                SharedString::from(t!("col.created").into_owned()),
                SharedString::from(self.services.shell.format_time(time)),
            ));
        }
        let ext = entry.extension();
        if !ext.is_empty() {
            facts.push((
                SharedString::from("Format"),
                SharedString::from(ext.to_ascii_uppercase()),
            ));
        }
        facts
    }

    /// The showcase's bottom bar: the key hints that still apply, and the item's place in the
    /// list.
    fn showcase_footer(&self, preview: &Preview, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let (index, total) = self.props.position;
        let video = self.video_keys_shown(preview);
        let audio = self.audio_shown(preview);
        let pages = match &preview.body {
            PreviewBody::Pdf(view) => view.render.pages > 1,
            PreviewBody::Slides(view) => view.deck.slides.len() > 1,
            _ => false,
        };
        let hint = |keys: &[&'static str], label: String| {
            div()
                .h(theme::h_ctx())
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::s_4())
                .children(keys.iter().copied().map(crate::components::Keycap::new))
                .child(div().ml(theme::s_2()).child(label))
        };
        let up = -std::f32::consts::FRAC_PI_2;
        div()
            .h(theme::h_ctx())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_16())
            .pl(theme::s_20())
            .pr(theme::s_12())
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle_raised())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_wrap()
                    .gap_x(theme::s_16())
                    .overflow_hidden()
                    .when(theme::h_ctx() > px(0.), |d| {
                        let arrows = if video {
                            Arrows::Seek
                        } else if pages && !self.props.side_by_side {
                            Arrows::Turn
                        } else {
                            Arrows::Step
                        };
                        let hints = showcase_hints(arrows, pages, video && !audio);
                        d.children(hints.into_iter().map(|(keys, label)| hint(keys, label)))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_2())
                    .child(super::super::view::buttons::ghost_button_turned(
                        "showcase-prev-item",
                        crate::assets::Icon::ChevronRight,
                        up,
                        index.is_some_and(|i| i > 0),
                        format!("{} (↑)", t!("preview.prev_item")),
                        cx.listener(|_, _: &gpui::ClickEvent, _, cx| {
                            cx.emit(PreviewEvent::Step { forward: false });
                        }),
                    ))
                    .child(
                        div()
                            .min_w(crate::theme::scaled_px(56.))
                            .flex()
                            .justify_center()
                            .text_color(theme::text_muted())
                            .child(
                                t!(
                                    "preview.position",
                                    index =
                                        arke_core::format::format_count(index.map_or(0, |i| i + 1)),
                                    total = arke_core::format::format_count(total)
                                )
                                .into_owned(),
                            ),
                    )
                    .child(super::super::view::buttons::ghost_button_turned(
                        "showcase-next-item",
                        crate::assets::Icon::ChevronRight,
                        up + std::f32::consts::PI,
                        index.is_some_and(|i| i + 1 < total),
                        format!("{} (↓)", t!("preview.next_item")),
                        cx.listener(|_, _: &gpui::ClickEvent, _, cx| {
                            cx.emit(PreviewEvent::Step { forward: true });
                        }),
                    )),
            )
    }
}

/// What Left and Right do in the showcase (the same choices the card's footer makes).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Arrows {
    /// Go to the previous and next item, as Up and Down.
    Step,
    /// Turn pages.
    Turn,
    /// Seek in a video or a song.
    Seek,
}

/// The showcase's key hints: those that fit a window-wide footer.
fn showcase_hints(
    arrows: Arrows,
    pages: bool,
    fullscreen: bool,
) -> Vec<(&'static [&'static str], String)> {
    let step: &[&str] = if arrows == Arrows::Step {
        &["←", "→", "↑", "↓"]
    } else {
        &["↑", "↓"]
    };
    let mut hints = vec![(step, t!("preview.ql_key_move").into_owned())];
    if pages {
        let keys: &[&str] = if arrows == Arrows::Turn {
            &["←", "→", "PgUp", "PgDn"]
        } else {
            &["PgUp", "PgDn"]
        };
        hints.push((keys, t!("preview.ql_key_pages").into_owned()));
    }
    if arrows == Arrows::Seek {
        hints.push((&["K"], t!("preview.ql_key_play").into_owned()));
        hints.push((&["←", "→"], t!("preview.ql_key_seek").into_owned()));
    }
    if fullscreen {
        hints.push((&["F"], t!("preview.ql_key_fullscreen").into_owned()));
    }
    hints.push((&["F"], t!("preview.showcase_leave").into_owned()));
    hints.push((&["Enter"], t!("menu.open").into_owned()));
    hints.push((&["Esc"], t!("toast.close").into_owned()));
    hints
}

/// The kinds whose plate is the catalogue (nothing of the file itself to show): used to decide
/// whether the stage is lit at all.
#[expect(dead_code, reason = "kept beside the plate's kinds for the next showcase panel")]
pub(super) fn has_picture(entry: &Entry) -> bool {
    matches!(
        file_kind(entry),
        FileKind::Image | FileKind::Pdf | FileKind::Video | FileKind::Audio
    )
}
