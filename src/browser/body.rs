//! What is under a browser tab's toolbar: the page, or what stands in for it
//! until there is one.

use browser::{DialogKind, Level, install};
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Corners, DispatchPhase, ElementInputHandler, HitboxBehavior, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Window, canvas, div, outline, point, px,
    relative, size,
};

use super::engine::{Setup, browser as the_browser};
use super::input::Drawn;
use super::live::Room;
use super::panel::BrowserPanel;
use crate::ui::tokens::browser as look;
use crate::ui::{self, Button, color, radius, size as sizes, space, text};

/// How many of the console's lines are shown.
const LINES: usize = 200;

impl BrowserPanel {
    pub(super) fn body(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let setup = the_browser(cx).read(cx).setup().clone();
        let page = self.page.read_with(cx, |page, _| {
            let state = page.state();
            let problem = page
                .problem()
                .cloned()
                .or_else(|| state.problem.clone().map(SharedString::from))
                .or_else(|| state.crashed.then(|| "The page crashed.".into()));
            (page.page().is_some(), page.url().is_none(), problem)
        });
        let (open, empty, problem) = page;
        // A page that is open already doesn't need the program again.
        if !open && !matches!(setup, Setup::Ready(_)) {
            return self.offer(&setup, cx);
        }
        if let Some(problem) = problem {
            return self.trouble(problem, cx);
        }
        if empty {
            return self.start_page(cx);
        }
        div()
            .id("web-page")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(self.screen(cx))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            // A quick click is over before the next frame, which is what
            // follows a drag.
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                this.mouse_up(event.position, &event.modifiers, cx);
            }))
            .on_mouse_move(cx.listener(|this, event, _, cx| {
                if this.pressed.is_none() {
                    this.mouse_move(event, cx);
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.mouse_left(cx);
                }
            }))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .children(self.question(cx))
            .into_any_element()
    }

    /// Something in the middle of the tab.
    fn middle(children: impl IntoElement) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .p(space::s6())
            .child(
                v_flex()
                    .w_full()
                    .max_w(look::card_width())
                    .gap(space::s3())
                    .items_center()
                    .text_center()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(children),
            )
            .into_any_element()
    }

    fn heading(words: impl Into<SharedString>) -> impl IntoElement {
        div()
            .text_size(text::base())
            .text_color(color::text())
            .child(words.into())
    }

    /// Asks before anything is downloaded, and shows how far it is.
    fn offer(&self, setup: &Setup, cx: &mut Context<Self>) -> AnyElement {
        let Some(build) = install::build() else {
            return Self::middle(
                "There is no browser for this kind of computer yet. openAE uses Chromium, which \
                 has no build for it.",
            );
        };
        let megabytes = |bytes: u64| bytes / 1_000_000;
        let whole = megabytes(build.size);
        let get = |label: &'static str| {
            Button::new("browser-download")
                .label(label)
                .primary()
                .on_click(cx.listener(|_, _, _, cx| {
                    the_browser(cx).update(cx, |browser, cx| browser.download(cx));
                }))
        };
        let card = v_flex().gap(space::s3()).items_center();
        Self::middle(match setup {
            Setup::Downloading(came) => {
                let done = (*came as f32 / build.size.max(1) as f32).clamp(0., 1.);
                card.w_full()
                    .child(Self::heading("Getting the browser"))
                    .child(
                        div()
                            .w_full()
                            .h(sizes::progress_height())
                            .rounded_full()
                            .bg(color::pressed())
                            .child(
                                div()
                                    .w(relative(done))
                                    .h_full()
                                    .rounded_full()
                                    .bg(color::accent()),
                            ),
                    )
                    .child(if *came < build.size {
                        format!("{} of {whole} MB", megabytes(*came))
                    } else {
                        "Unpacking".to_owned()
                    })
                    .child(
                        Button::new("browser-download-stop")
                            .label("Stop")
                            .secondary()
                            .on_click(cx.listener(|_, _, _, cx| {
                                the_browser(cx).update(cx, |browser, cx| browser.stop_download(cx));
                            })),
                    )
            }
            Setup::Failed(problem) => card
                .child(Self::heading("The browser didn't download"))
                .child(problem.clone())
                .child(get("Try again")),
            Setup::Missing | Setup::Ready(_) => card
                .child(Self::heading("Browser tabs need Chromium"))
                .child(format!(
                    "openAE downloads it once from Google's servers, {whole} MB, and keeps it to \
                     itself. Your own browser isn't used or changed."
                ))
                .child(get("Download")),
        })
    }

    fn trouble(&self, problem: SharedString, cx: &mut Context<Self>) -> AnyElement {
        Self::middle(
            v_flex()
                .gap(space::s3())
                .items_center()
                .child(Self::heading("This page didn't open"))
                .child(problem)
                .child(
                    Button::new("browser-again")
                        .label("Try again")
                        .secondary()
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                ),
        )
    }

    /// Where to go from an empty tab: the project's own dev servers.
    fn start_page(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.servers.is_empty() {
            return Self::middle(
                v_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(Self::heading("Nothing open yet"))
                    .child(
                        "Type an address above. A port on its own, such as 3000, opens the dev \
                         server there.",
                    ),
            );
        }
        let servers = self.servers.iter().enumerate().map(|(at, url)| {
            let url = url.clone();
            Button::new(("browser-server", at))
                .icon(IconName::Globe)
                .label(url.to_string())
                .secondary()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open(url.clone(), window, cx);
                }))
        });
        Self::middle(
            v_flex()
                .gap(space::s2())
                .items_center()
                .child(Self::heading("Running in your terminals"))
                .children(servers),
        )
    }

    /// The page's picture, in the room it is given.
    fn screen(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let before = this.clone();
        canvas(
            move |area, window, cx| {
                let page = before.read(cx).page.clone();
                let points = |length: Pixels| f32::from(length).floor().max(1.) as u32;
                let tab = (
                    points(area.size.width),
                    points(area.size.height),
                    f64::from(window.scale_factor()),
                );
                page.update(cx, |page, cx| page.drawn(tab, cx));
                let (picture, place) = {
                    let page = page.read(cx);
                    let scale = page.page().map_or(1., |page| page.scale()) as f32;
                    let picture = page.picture().cloned();
                    let place = picture.as_ref().map(|picture| {
                        let pixels = picture.size(0);
                        let points = size(
                            px(pixels.width.0 as f32 / scale),
                            px(pixels.height.0 as f32 / scale),
                        );
                        place(area, points, page.room())
                    });
                    (picture, place)
                };
                before.update(cx, |this, _| this.drawn = place);
                let hitbox = window.insert_hitbox(area, HitboxBehavior::Normal);
                (picture.zip(place), hitbox)
            },
            move |area, (picture, hitbox), window, cx| {
                let (focus, pressed, pointer, console) = {
                    let this = this.read(cx);
                    (
                        this.focus.clone(),
                        this.pressed.is_some(),
                        this.pointer,
                        this.console,
                    )
                };
                window.handle_input(&focus, ElementInputHandler::new(area, this.clone()), cx);
                window.set_cursor_style(pointer, &hitbox);
                if let Some((picture, drawn)) = picture {
                    // The tab's card has round corners at the bottom.
                    let filling = drawn.area.origin == area.origin;
                    let round = if filling && !console {
                        radius::card()
                    } else {
                        px(0.)
                    };
                    let _ = window.paint_image(
                        drawn.area.intersect(&area),
                        drawn.area,
                        Corners {
                            bottom_left: round,
                            bottom_right: round,
                            ..Corners::default()
                        },
                        picture,
                        0,
                        false,
                    );
                    if !filling {
                        window.paint_quad(outline(
                            drawn.area.dilate(px(1.)),
                            color::border(),
                            gpui_kit::BorderStyle::Solid,
                        ));
                    }
                }
                // A drag goes on outside the page.
                if pressed {
                    let moved = this.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |this, cx| {
                                if event.pressed_button.is_none() {
                                    this.mouse_up(event.position, &event.modifiers, cx);
                                } else {
                                    this.mouse_move(event, cx);
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            this.update(cx, |this, cx| {
                                this.mouse_up(event.position, &event.modifiers, cx);
                            });
                        }
                    });
                }
            },
        )
        .size_full()
    }

    /// What the page asks, over it.
    fn question(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let page = self.page.read(cx);
        let dialog = page.dialog()?;
        let site = page.url().filter(browser::Url::has_host).map_or_else(
            || "This page".to_owned(),
            |url| browser::address::site(&url),
        );
        let (title, yes, no) = match dialog.kind {
            DialogKind::Alert => (format!("{site} says"), "OK", None),
            DialogKind::Confirm => (format!("{site} asks"), "OK", Some("Cancel")),
            DialogKind::Prompt(_) => (format!("{site} asks"), "OK", Some("Cancel")),
            DialogKind::Leave => ("Leave this page?".to_owned(), "Leave", Some("Stay")),
        };
        let words = match dialog.kind {
            DialogKind::Leave => "What you entered may not be saved.".to_owned(),
            _ => dialog.message.clone(),
        };
        let field = matches!(dialog.kind, DialogKind::Prompt(_))
            .then(|| ui::field(&self.answer, cx).into_any_element());
        let answer = |id: &'static str, label: &'static str, accept: bool| {
            Button::new(id)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.answer(accept, cx);
                    this.focus.focus(window, cx);
                }))
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .p(space::s6())
                .child(
                    v_flex()
                        .w_full()
                        .max_w(look::card_width())
                        .p(space::s4())
                        .gap(space::s3())
                        .rounded(radius::XL)
                        .border_1()
                        .border_color(color::border())
                        .bg(color::dialog())
                        .shadow_lg()
                        .text_size(text::sm())
                        .child(Self::heading(title))
                        .child(
                            div()
                                .id("browser-question")
                                .max_h(look::console_height())
                                .overflow_y_scroll()
                                .text_color(color::text_secondary())
                                .child(words),
                        )
                        .children(field)
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(space::s2())
                                .children(no.map(|no| answer("browser-no", no, false).secondary()))
                                .child(answer("browser-yes", yes, true).primary()),
                        ),
                ),
        )
    }

    /// What the page's console says, under the page.
    pub(super) fn console_drawer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.console {
            return None;
        }
        let lines = self
            .page
            .read(cx)
            .page()
            .map(|page| page.console())
            .unwrap_or_default();
        let newest = lines.last().map_or(0, |line| line.number);
        if self.console_seen != newest {
            self.console_seen = newest;
            self.console_scroll.scroll_to_bottom();
        }
        let from = lines.len().saturating_sub(LINES);
        let rows = lines[from..].iter().map(|line| {
            let ink = match line.level {
                Level::Error => color::danger(),
                Level::Warning => color::warning(),
                Level::Info => color::text(),
            };
            h_flex()
                .items_start()
                .gap(space::s3())
                .px(space::s3())
                .py(space::s1())
                .border_b_1()
                .border_color(color::border_subtle())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(ink)
                        .child(line.text.clone()),
                )
                .children(line.source.as_deref().map(|source| {
                    // The file is enough; its folders only push it out of view.
                    let file = source.rsplit('/').next().unwrap_or(source).to_owned();
                    div()
                        .flex_shrink_0()
                        .max_w(relative(0.4))
                        .truncate()
                        .text_color(color::text_tertiary())
                        .child(file)
                }))
        });
        let list = div()
            .id("browser-console-lines")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.console_scroll)
            .font_family(ui::fonts::code())
            .text_size(text::xs())
            .children(rows);
        Some(
            div()
                .relative()
                .flex_shrink_0()
                .h(look::console_height())
                .border_t_1()
                .border_color(color::border())
                .bg(color::sunken())
                .child(if lines.is_empty() {
                    ui::note("The console is empty").into_any_element()
                } else {
                    list.into_any_element()
                })
                .vertical_scrollbar(&self.console_scroll)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .into_any_element(),
        )
    }
}

/// Where a page of `points` goes in `area`. At a device's size it is
/// centered and shrunk to fit; it is never enlarged.
fn place(area: Bounds<Pixels>, points: gpui_kit::Size<Pixels>, room: Room) -> Drawn {
    if room == Room::Fill {
        return Drawn {
            area: Bounds::new(area.origin, points),
            factor: 1.,
        };
    }
    let margin = look::margin();
    let fits = |room: Pixels, needs: Pixels| (room - margin * 2.).max(px(1.)) / needs.max(px(1.));
    let factor = fits(area.size.width, points.width)
        .min(fits(area.size.height, points.height))
        .min(1.);
    let shown = size(points.width * factor, points.height * factor);
    let left = ((area.size.width - shown.width) / 2.).max(margin);
    Drawn {
        area: Bounds::new(area.origin + point(left, margin), shown),
        factor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_shrunk_to_fit_and_never_enlarged() {
        let area = Bounds::new(point(px(100.), px(50.)), size(px(824.), px(624.)));
        let small = place(area, size(px(390.), px(300.)), Room::Phone);
        assert_eq!(small.factor, 1.);
        assert_eq!(small.area.origin, point(px(317.), px(62.)));
        let large = place(area, size(px(1600.), px(900.)), Room::Desktop);
        assert_eq!(large.factor, 0.5);
        assert_eq!(large.area.size, size(px(800.), px(450.)));
        // A page that fills the tab keeps its size while the tab changes.
        let filling = place(area, size(px(900.), px(700.)), Room::Fill);
        assert_eq!((filling.factor, filling.area.origin), (1., area.origin));
    }
}
