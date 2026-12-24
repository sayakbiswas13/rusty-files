//! The preview panel (Alt+P) and quick look (Space): a larger look at the
//! item under the cursor, with its details.

use crate::icons;
use crate::theme::{self, Theme};
use crate::workspace::Workspace;
use bolt_core::format::{human_size, kind_label, local_datetime};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;

/// Text loaded for the item being previewed.
pub struct PreviewText {
    pub path: PathBuf,
    /// `None` while loading; then the text, or the reason there is none.
    pub result: Option<Result<SharedString, &'static str>>,
    pub _task: Task<()>,
}

/// A PDF page, document text or media frame loaded for the item being previewed.
pub struct PreviewRich {
    pub path: PathBuf,
    /// The page asked for, for documents with pages.
    pub page: u32,
    /// `None` while loading; then what there is to show, or the reason there is nothing.
    pub result: Option<Result<RichView, SharedString>>,
    pub _task: Task<()>,
}

#[derive(Clone)]
pub struct RichView {
    pub picture: Option<Arc<Image>>,
    pub text: Option<SharedString>,
    pub caption: SharedString,
    pub pages: u32,
}

/// Everything the panel shows about one item, copied out of the listing.
struct Subject {
    path: PathBuf,
    name: SharedString,
    kind: String,
    size: Option<String>,
    modified: String,
    glyph: &'static str,
    is_dir: bool,
    picture: bool,
    text: bool,
    /// A PDF, an Office document, or video or audio.
    rich: Option<bolt_core::rich::Kind>,
}

impl Workspace {
    fn preview_subject(&self) -> Option<Subject> {
        let tab = self.tab();
        let entry_ix = tab.cursor.filter(|&e| tab.selection.contains(e))?;
        let entry = *tab.listing.entries().get(entry_ix as usize)?;
        let ext = tab.listing.ext(entry_ix as usize);
        let ext_text = String::from_utf16_lossy(ext);
        let readable = !entry.is_dir() && !entry.is_cloud_placeholder();
        Some(Subject {
            path: tab.entry_path(entry_ix),
            name: tab.listing.name_string(entry_ix as usize).into(),
            kind: kind_label(entry.is_dir(), entry.is_link(), ext),
            size: (!entry.is_dir()).then(|| human_size(entry.size)),
            modified: local_datetime(entry.modified),
            glyph: if entry.is_dir() {
                icons::FOLDER
            } else {
                icons::for_extension(ext)
            },
            is_dir: entry.is_dir(),
            picture: readable && entry.size <= theme::THUMBNAIL_MAX_BYTES && icons::is_picture(ext),
            text: readable && bolt_core::preview::is_text_ext(&ext_text),
            rich: bolt_core::rich::kind_of(&ext_text).filter(|_| readable),
        })
    }

    /// Starts loading text for the previewed item when it changes. Called from
    /// render; the read itself happens on a background thread.
    pub(crate) fn sync_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Playback belongs to the file the panel shows: another file, or no panel, ends it.
        if let Some(playing) = &self.playing
            && (!self.preview_open
                || !bolt_core::player::active()
                || self.preview_subject().map(|s| s.path).as_ref() != Some(playing))
        {
            self.playing = None;
            bolt_core::player::stop();
        }
        if !self.preview_open && !self.quick_look {
            return;
        }
        self.sync_preview_rich(window, cx);
        let wanted = self.preview_subject().filter(|s| s.text).map(|s| s.path);
        if self.preview_text.as_ref().map(|p| &p.path) == wanted.as_ref() {
            return;
        }
        self.preview_text = wanted.map(|path| {
            let target = path.clone();
            let task = cx.spawn(async move |this, cx| {
                let read = target.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { bolt_core::preview::text_head(&read, theme::PREVIEW_TEXT_BYTES) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(preview) = this.preview_text.as_mut().filter(|p| p.path == target) {
                        preview.result = Some(result.map(SharedString::from));
                        cx.notify();
                    }
                });
            });
            PreviewText {
                path,
                result: None,
                _task: task,
            }
        });
    }

    /// Starts loading the PDF page, document text or media frame for the previewed item when it changes.
    fn sync_preview_rich(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.preview_subject().and_then(|s| Some((s.path, s.rich?)));
        let same_file = self.preview_rich.as_ref().map(|p| &p.path) == wanted.as_ref().map(|w| &w.0);
        if !same_file {
            self.preview_page = 0;
        }
        let page = self.preview_page;
        if same_file && self.preview_rich.as_ref().is_none_or(|p| p.page == page) {
            return;
        }
        // The picture that was showing is decoded and uploaded: give both back.
        if let Some(old) = self.preview_rich.take().and_then(|p| p.result?.ok()?.picture) {
            if let Some(decoded) = old.clone().get_render_image(window, cx) {
                cx.drop_image(decoded, Some(window));
            }
            old.remove_asset(cx);
        }
        self.preview_rich = wanted.map(|(path, kind)| {
            let target = path.clone();
            let task = cx.spawn(async move |this, cx| {
                let read = target.clone();
                let loaded = cx
                    .background_executor()
                    .spawn(async move {
                        let limits = bolt_core::rich::Limits {
                            picture_px: theme::PREVIEW_RENDER_PX,
                            max_file_bytes: theme::PREVIEW_RICH_MAX_BYTES,
                            text_chars: theme::PREVIEW_RICH_TEXT_CHARS,
                        };
                        bolt_core::rich::load_page(&read, kind, limits, page)
                    })
                    .await;
                let view = loaded.map_err(SharedString::from).map(|rich| RichView {
                    picture: rich.picture.map(|(format, bytes)| {
                        let format = match format {
                            bolt_core::rich::PictureFormat::Png => ImageFormat::Png,
                            bolt_core::rich::PictureFormat::Bmp => ImageFormat::Bmp,
                        };
                        Arc::new(Image::from_bytes(format, bytes))
                    }),
                    text: rich.text.map(SharedString::from),
                    caption: rich.caption.into(),
                    pages: rich.pages,
                });
                let _ = this.update(cx, |this, cx| {
                    if let Some(preview) = this
                        .preview_rich
                        .as_mut()
                        .filter(|p| p.path == target && p.page == page)
                    {
                        preview.result = Some(view);
                        cx.notify();
                    }
                });
            });
            PreviewRich {
                path,
                page,
                result: None,
                _task: task,
            }
        });
    }

    /// The icon shown when there is nothing better, with an optional line under it.
    fn preview_icon(&self, subject: &Subject, height: Pixels, note: Option<SharedString>, t: &Theme) -> AnyElement {
        div()
            .h(height)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::S3)
            .child(
                Icon::default()
                    .path(subject.glyph)
                    .size(theme::PREVIEW_ICON)
                    .text_color(if subject.is_dir { t.folder } else { t.text_secondary }),
            )
            .when_some(note, |el, note| {
                el.child(
                    div()
                        .text_size(theme::TEXT_SMALL)
                        .text_color(t.text_secondary)
                        .text_center()
                        .child(note),
                )
            })
            .into_any_element()
    }

    fn preview_rich_body(&self, subject: &Subject, art_size: Pixels, t: &Theme) -> AnyElement {
        let loaded = self
            .preview_rich
            .as_ref()
            .filter(|p| p.path == subject.path)
            .and_then(|p| p.result.clone());
        let small = art_size.min(theme::PREVIEW_ART);
        let view = match loaded {
            None => return self.preview_icon(subject, small, Some("Loading\u{2026}".into()), t),
            Some(Err(reason)) => return self.preview_icon(subject, small, Some(reason), t),
            Some(Ok(view)) => view,
        };
        let caption = (!view.caption.is_empty()).then(|| {
            div()
                .text_size(theme::TEXT_SMALL)
                .text_color(t.text_secondary)
                .child(view.caption.clone())
        });
        let body = if let Some(picture) = view.picture {
            div()
                .w_full()
                .px(theme::S3)
                .child(
                    div()
                        .relative()
                        .w_full()
                        .child(
                            img(picture)
                                .w_full()
                                .h(art_size)
                                .rounded(theme::RADIUS_INNER)
                                // A hairline frame, so a picture the colour of the panel still has an edge.
                                .border(theme::BORDER)
                                .border_color(t.border)
                                .object_fit(ObjectFit::Contain),
                        )
                        .children(
                            (art_size == theme::PREVIEW_ART)
                                .then(|| self.player_probe(subject))
                                .flatten(),
                        ),
                )
                .into_any_element()
        } else if let Some(text) = view.text {
            div()
                .id("preview-doc")
                .w_full()
                .h(art_size)
                .p(theme::S3)
                .overflow_hidden()
                .rounded(theme::RADIUS_INNER)
                .bg(t.hover)
                .border(theme::BORDER)
                .border_color(t.border)
                .text_size(theme::TEXT_SMALL)
                .text_color(t.text)
                .child(text)
                .into_any_element()
        } else {
            self.preview_icon(subject, small, None, t)
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::S2)
            .child(body)
            .children(caption)
            .into_any_element()
    }

    fn preview_body(&self, subject: &Subject, large: bool, t: &Theme) -> AnyElement {
        let art_size = if large {
            theme::QUICK_LOOK_ART
        } else {
            theme::PREVIEW_ART
        };
        if subject.picture {
            return div()
                .w_full()
                .px(theme::S3)
                .child(
                    img(subject.path.clone())
                        .w_full()
                        .h(art_size)
                        .rounded(theme::RADIUS_INNER)
                        // A hairline frame, so a picture the colour of the panel still has an edge.
                        .border(theme::BORDER)
                        .border_color(t.border)
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element();
        }
        if subject.text {
            let loaded = self
                .preview_text
                .as_ref()
                .filter(|p| p.path == subject.path)
                .and_then(|p| p.result.clone());
            let (text, color): (SharedString, Hsla) = match loaded {
                Some(Ok(text)) if text.is_empty() => ("This file is empty.".into(), t.text_disabled),
                Some(Ok(text)) => (text, t.text),
                Some(Err(reason)) => (reason.into(), t.text_disabled),
                None => ("Loading\u{2026}".into(), t.text_disabled),
            };
            return div()
                .id("preview-text")
                .w_full()
                .h(art_size)
                .p(theme::S3)
                .overflow_hidden()
                .rounded(theme::RADIUS_INNER)
                .bg(t.hover)
                .border(theme::BORDER)
                .border_color(t.border)
                .font_family(theme::FONT_MONO)
                .text_size(theme::TEXT_SMALL)
                .text_color(color)
                .child(text)
                .into_any_element();
        }
        if subject.rich.is_some() {
            return self.preview_rich_body(subject, art_size, t);
        }
        self.preview_icon(subject, art_size.min(theme::PREVIEW_ART), None, t)
    }

    /// Previous and next page, for a document with more than one page.
    fn page_turner(&self, subject: &Subject, t: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let pages = self
            .preview_rich
            .as_ref()
            .filter(|p| p.path == subject.path)
            .and_then(|p| p.result.as_ref()?.as_ref().ok())
            .map(|view| view.pages)
            // While the next page loads, the buttons stay where they were.
            .or_else(|| (self.preview_page > 0).then_some(self.preview_page + 1))?;
        if pages < 2 {
            return None;
        }
        let page = self.preview_page.min(pages - 1);
        let hover = t.hover;
        let turn =
            |id: &'static str, glyph: &'static str, label: &'static str, to: Option<u32>, cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .p(theme::S1)
                    .rounded(theme::RADIUS_INNER)
                    .role(Role::Button)
                    .aria_label(label)
                    .when(to.is_some(), |el| el.cursor_pointer().hover(move |s| s.bg(hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(to) = to {
                            this.preview_page = to;
                            cx.notify();
                        }
                    }))
                    .child(super::icon(glyph, if to.is_some() { t.text } else { t.text_disabled }))
            };
        Some(
            div()
                .flex()
                .items_center()
                .gap(theme::S3)
                .child(turn("page-prev", icons::BACK, "Previous page", page.checked_sub(1), cx))
                .child(
                    div()
                        .text_size(theme::TEXT_SMALL)
                        .text_color(t.text_secondary)
                        .child(format!("{} / {pages}", page + 1)),
                )
                .child(turn(
                    "page-next",
                    icons::FORWARD,
                    "Next page",
                    (page + 1 < pages).then_some(page + 1),
                    cx,
                )),
        )
    }

    /// Pause, seek bar with times, and volume, for the file playing in the panel.
    fn player_controls(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let status = bolt_core::player::status();
        let clock = |ms: i64| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60);
        let played = if status.duration_ms > 0 {
            (status.position_ms as f32 / status.duration_ms as f32).clamp(0., 1.)
        } else {
            0.
        };
        // One bar: a thin track with an accent fill, inside a taller area that takes the press or drag.
        let bar = |ix: usize, label: &'static str, filled: f32, cx: &mut Context<Self>| {
            let painted = self.player_bars[ix].clone();
            let apply = move |this: &mut Self, x: Pixels, cx: &mut Context<Self>| {
                let bounds = this.player_bars[ix].get();
                if bounds.size.width <= px(0.) {
                    return;
                }
                let part = ((x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
                if ix == 0 {
                    let length = bolt_core::player::status().duration_ms;
                    bolt_core::player::seek_to((length as f32 * part) as i64);
                } else {
                    bolt_core::player::set_volume((part * 100.).round() as i64);
                }
                cx.notify();
            };
            div()
                .id(("player-bar", ix))
                .h(theme::PLAYER_HIT)
                .flex()
                .items_center()
                .cursor_pointer()
                .role(Role::Slider)
                .aria_label(label)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| apply(this, event.position.x, cx)),
                )
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        apply(this, event.position.x, cx);
                    }
                }))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(theme::S1)
                        .rounded_full()
                        .bg(t.border_strong)
                        .child(div().h_full().w(relative(filled)).rounded_full().bg(t.accent))
                        .child(
                            canvas(move |bounds, _, _| painted.set(bounds), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        ),
                )
        };
        let hover = t.hover;
        let small = |text: String| {
            div()
                .flex_none()
                .text_size(theme::TEXT_SMALL)
                .text_color(t.text_secondary)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(theme::S2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(theme::S2)
                    .child(
                        div()
                            .id("player-pause")
                            .flex_none()
                            .p(theme::S1)
                            .rounded(theme::RADIUS_INNER)
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label(if status.paused { "Play" } else { "Pause" })
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(|_, _, _, cx| {
                                bolt_core::player::toggle();
                                cx.notify();
                            }))
                            .child(super::icon(
                                if status.paused { icons::PLAY } else { icons::PAUSE },
                                t.text,
                            )),
                    )
                    .child(bar(0, "Position", played, cx).flex_1())
                    .child(small(format!(
                        "{} / {}",
                        clock(status.position_ms),
                        clock(status.duration_ms)
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .justify_center()
                    .gap(theme::S2)
                    .child(super::icon(icons::VOLUME, t.text_secondary))
                    .child(bar(1, "Volume", status.volume as f32 / 100., cx).w(theme::PLAYER_VOLUME_WIDTH))
                    .child(small(format!("{}%", status.volume))),
            )
    }

    /// While `subject` is playing: an invisible layer over its picture that tells the player where to draw.
    /// Sound-only files get no picture, and neither does anything while a menu or dialog could cover it
    /// (the player's picture is a child window, which always draws above the app's own drawing).
    fn player_probe(&self, subject: &Subject) -> Option<impl IntoElement + use<>> {
        if self.playing.as_ref() != Some(&subject.path) {
            return None;
        }
        let video = subject
            .path
            .extension()
            .is_some_and(|ext| theme::VIDEO_TYPES.contains(&ext.to_string_lossy().to_ascii_lowercase().as_str()));
        let covered = self.menu.is_some() || self.dialog.is_some() || self.palette.is_some() || self.quick_look;
        Some(
            canvas(
                move |bounds, window, _| {
                    if !video || covered {
                        return bolt_core::player::place(None);
                    }
                    // Never outside the panel: a squeezed panel clips its picture, and so must the player.
                    let bounds = bounds.intersect(&window.content_mask().bounds);
                    let scale = window.scale_factor();
                    let px = |value: Pixels| (f32::from(value) * scale).round() as i32;
                    bolt_core::player::place(Some((
                        px(bounds.origin.x),
                        px(bounds.origin.y),
                        px(bounds.size.width),
                        px(bounds.size.height),
                    )));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    fn preview_details(&self, subject: &Subject, t: &Theme) -> Div {
        let line = |label: &'static str, value: String| {
            div()
                .flex()
                .gap(theme::S3)
                .child(
                    div()
                        .w(theme::PREVIEW_LABEL)
                        .flex_none()
                        .text_color(t.text_secondary)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(theme::S2)
            .text_size(theme::TEXT_SMALL)
            .child(line("Type", subject.kind.clone()))
            .when_some(subject.size.clone(), |el, size| el.child(line("Size", size)))
            .child(line("Modified", subject.modified.clone()))
            .child(line(
                "Location",
                subject
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ))
    }

    /// The panel on the right of the file list.
    pub(crate) fn render_preview_panel(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .id("preview")
            .w(theme::PREVIEW_WIDTH)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::S4)
            .p(theme::S4)
            .mr(theme::S2)
            .overflow_hidden()
            .bg(t.surface)
            .border(theme::BORDER)
            .border_color(t.border)
            .rounded(theme::RADIUS)
            .role(Role::Group)
            .aria_label("Preview");
        match self.preview_subject() {
            Some(subject) => panel
                // A different file fades in rather than snapping.
                .child(super::fade_in(
                    ("preview-in", {
                        use std::hash::{Hash, Hasher};
                        let mut hasher = std::collections::hash_map::DefaultHasher::new();
                        subject.path.hash(&mut hasher);
                        hasher.finish()
                    }),
                    div().child(self.preview_body(&subject, false, t)),
                    t,
                ))
                .when(self.playing.as_ref() == Some(&subject.path), |panel| {
                    panel.child(self.player_controls(t, cx))
                })
                .children(self.page_turner(&subject, t, cx))
                .child(
                    div()
                        .w_full()
                        .text_size(theme::TEXT_TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_center()
                        .line_clamp(3)
                        .child(subject.name.clone()),
                )
                .child(self.preview_details(&subject, t))
                .when(subject.rich == Some(bolt_core::rich::Kind::Media), |panel| {
                    let (path, hover, pressed) = (subject.path.clone(), t.hover, t.pressed);
                    let playing = self.playing.as_ref() == Some(&path);
                    panel.child(
                        div()
                            .id("preview-play")
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .h(theme::ROW_HEIGHT)
                            .px(theme::S4)
                            .rounded(theme::RADIUS)
                            .border(theme::BORDER)
                            .border_color(t.border_strong)
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label("Play")
                            .hover(move |s| s.bg(hover))
                            .active(move |s| s.bg(pressed))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.playing.as_ref() == Some(&path) {
                                    this.stop_media(cx);
                                } else {
                                    this.play_media(path.clone(), cx);
                                }
                            }))
                            .child(super::icon(if playing { icons::CLOSE } else { icons::PLAY }, t.text))
                            .child(if playing { "Stop" } else { "Play" }),
                    )
                }),
            None => panel.child(super::state_message(
                icons::FILE,
                "Nothing selected",
                "Select a file to preview it here.",
                t,
            )),
        }
    }

    /// Quick look: a large preview over the window, toggled with Space.
    pub(crate) fn render_quick_look(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.quick_look {
            return None;
        }
        let subject = self.preview_subject()?;
        let card = div()
            .id("quick-look")
            .occlude()
            .w(theme::QUICK_LOOK_WIDTH)
            .max_w(relative(0.9))
            .p(theme::S6)
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::S4)
            .rounded(theme::RADIUS)
            .bg(t.elevated)
            .border(theme::BORDER)
            .border_color(t.border_strong)
            .shadow(t.elevation())
            .role(Role::Dialog)
            .aria_label(subject.name.clone())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.preview_body(&subject, true, t))
            .child(
                div()
                    .text_size(theme::TEXT_TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(subject.name.clone()),
            )
            .child(self.preview_details(&subject, t));
        let scrim = div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.quick_look = false;
                    cx.notify();
                }),
            )
            .child(super::pop_in("quick-look-pop", card, t));
        Some(super::fade_in("quick-look-fade", scrim, t))
    }
}
