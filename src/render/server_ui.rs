//! Drawing the add-server dialog, the sign-out confirmation and the server
//! row menu. The logic behind them is in `server_ui.rs` and `server_dialog.rs`.
use super::*;
use crate::server_dialog::Step;
use crate::webdav::accounts::AccountKind;

pub(super) const NEXTCLOUD_ICON: &[u8] =
    include_bytes!("../../assets/cloud-provider-icons/nextcloud.svg");

/// Nextcloud's blue. Icons are drawn as masks in the text colour, so the
/// mark takes its colour from here rather than from its SVG.
const NEXTCLOUD_BLUE: u32 = 0x0082c9;

/// The sidebar and dialog icon for a server of `kind`.
pub(super) fn server_icon(kind: portable_devices::DeviceKind) -> Icon {
    match kind {
        portable_devices::DeviceKind::Nextcloud => Icon::new(IconName::Cloud)
            .data(NEXTCLOUD_ICON)
            .text_color(rgb(NEXTCLOUD_BLUE)),
        _ => Icon::new(IconName::Globe),
    }
}

/// One line of muted help text.
fn hint(text: impl Into<SharedString>, palette: config::Resolved) -> Div {
    div()
        .text_xs()
        .text_color(text_faint(palette))
        .child(text.into())
}

fn field_label(text: &'static str, palette: config::Resolved) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(text_dim(palette))
        .child(text)
}

/// A thin bar that slides while work runs. It says "busy" without a
/// spinner competing with the dialog's text.
fn working_bar(id: &'static str, palette: config::Resolved) -> AnyElement {
    div()
        .relative()
        .h(px(3.0))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(config::mix(bg_main(palette), text_main(palette), 0.08))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(relative(0.35))
                .rounded_full()
                .bg(accent(palette))
                .with_animation(
                    id,
                    gpui_kit::Animation::new(Duration::from_millis(1100))
                        .repeat()
                        .with_easing(motion::ease_out_cubic)
                        .with_max_fps(30.0),
                    |bar, progress| bar.left(relative(progress * 1.0 - 0.35)),
                ),
        )
        .into_any_element()
}

/// The browser wait: the server's mark in the middle, two rings breathing
/// outwards and an arc circling it, like a call that is ringing. It runs
/// at 30 frames a second and only while the dialog waits.
fn waiting_beacon(palette: config::Resolved) -> AnyElement {
    const SIZE: f32 = 120.0;
    let color = accent(palette);
    let ground = bg_main(palette);
    // The animated canvas sits in its own layer so the icon, added after it,
    // paints on top of the core disc.
    let rings = div().absolute().inset_0().with_animation(
        "server-waiting-beacon",
        gpui_kit::Animation::new(Duration::from_millis(2400))
            .repeat()
            .with_max_fps(30.0),
        move |element, progress| {
            element.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let center = bounds.center();
                        let core = 26.0_f32;
                        let ring = |radius: f32, width: f32, from: f32, to: f32| {
                            let mut builder = PathBuilder::stroke(px(width));
                            let steps = ((to - from).abs() * 48.0).ceil().max(8.0) as usize;
                            for step in 0..=steps {
                                let angle = from + (to - from) * step as f32 / steps as f32;
                                let point = point(
                                    center.x + px(radius * angle.cos()),
                                    center.y + px(radius * angle.sin()),
                                );
                                if step == 0 {
                                    builder.move_to(point);
                                } else {
                                    builder.line_to(point);
                                }
                            }
                            builder.build().ok()
                        };
                        // Two rings breathe out from the core, half a
                        // cycle apart, fading as they grow.
                        for offset in [0.0, 0.5] {
                            let phase = (progress + offset).rem_euclid(1.0);
                            let eased = motion::ease_out_cubic(phase);
                            let radius = core + 6.0 + eased * (SIZE * 0.5 - core - 8.0);
                            if let Some(path) = ring(radius, 2.0, 0.0, std::f32::consts::TAU) {
                                let mut tint = color;
                                tint.a = 0.38 * (1.0 - phase);
                                window.paint_path(path, tint);
                            }
                        }
                        // The core disc.
                        if let Some(path) = ring(core * 0.5, core, 0.0, std::f32::consts::TAU) {
                            window.paint_path(path, config::mix(ground, color, 0.12));
                        }
                        // An arc orbiting the core, speeding through the
                        // top of each turn.
                        let start = motion::ease_out_cubic(progress) * std::f32::consts::TAU
                            - std::f32::consts::FRAC_PI_2;
                        if let Some(path) = ring(core + 4.0, 3.0, start, start + 1.4) {
                            window.paint_path(path, color);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
        },
    );
    div()
        .relative()
        .size(px(SIZE))
        .flex_shrink_0()
        .child(rings)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Cloud)
                        .data(NEXTCLOUD_ICON)
                        .text_color(rgb(NEXTCLOUD_BLUE))
                        .size(px(30.0)),
                ),
        )
        .into_any_element()
}

impl Drift {
    pub(super) fn server_properties_el(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let properties = self.servers.properties.clone()?;
        let palette = self.palette;
        let rows = properties
            .rows
            .into_iter()
            .map(|(label, value)| {
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_3()
                    .py_1()
                    .child(
                        div()
                            .w(px(104.0))
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(text_dim(palette))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_sm()
                            .text_color(text_main(palette))
                            .child(value),
                    )
            })
            .collect::<Vec<_>>();
        let dialog = modal_dialog::card("server-properties-dialog", 460.0, cx, palette)
            .test_support()
            .child(modal_dialog::header(
                properties.title,
                Some(&properties.subtitle),
                palette,
            ))
            .child(
                div()
                    .px_4()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(rows),
            )
            .child(
                modal_dialog::footer(palette).child(
                    modal_dialog::button(
                        "server-properties-close",
                        "Close",
                        true,
                        true,
                        |this, window, cx| {
                            this.close_overlay_if(Overlay::ServerProperties);
                            window.focus(&this.chrome.focus_handle, cx);
                            cx.notify();
                        },
                        cx,
                        palette,
                    )
                    .test_support(),
                ),
            );
        Some(
            modal_dialog::backdrop(
                "server-properties-backdrop",
                |this, window, cx| {
                    this.close_overlay_if(Overlay::ServerProperties);
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                },
                cx,
            )
            .test_support()
            .child(dialog)
            .into_any_element(),
        )
    }

    pub(super) fn server_dialog_el(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = self.palette;
        let dialog = self.servers.dialog.as_ref()?;
        let model = &dialog.model;
        let step = model.step().clone();
        let busy = model.busy();
        let again = model.again().map(|again| again.name.clone());
        let server = model.server_url().map(str::to_string);
        let generation = model.generation();
        let (title, description) = match (&again, &step) {
            (Some(name), _) => (format!("Sign in to {name} again"), None),
            (None, Step::Address | Step::Probing) => (
                "Add a server".to_string(),
                Some("Browse a Nextcloud or WebDAV server like a drive."),
            ),
            (None, _) => ("Add a server".to_string(), None),
        };

        // The server, once known, as a chip under the title.
        let nextcloud = model.password_kind() == AccountKind::Nextcloud;
        let server_chip = server
            .clone()
            .filter(|_| !matches!(step, Step::Address | Step::Probing))
            .map(|url| {
                let kind = if nextcloud {
                    portable_devices::DeviceKind::Nextcloud
                } else {
                    portable_devices::DeviceKind::WebDav
                };
                let detail = match model.nextcloud_version() {
                    Some((product, version)) if !version.is_empty() => {
                        format!("{product} {version}")
                    }
                    Some((product, _)) => product.to_string(),
                    None => "WebDAV".to_string(),
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(config::mix(bg_main(palette), text_main(palette), 0.05))
                    .child(server_icon(kind).small())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_sm()
                            .text_color(text_main(palette))
                            .child(url),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(text_faint(palette))
                            .child(detail),
                    )
            });

        let body: AnyElement = match &step {
            Step::Address | Step::Probing => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(field_label("Server address", palette))
                .child(
                    Input::new(&dialog.address)
                        .disabled(busy)
                        .appearance(true)
                        .bordered(true)
                        .cleanable(!busy),
                )
                .child(if busy {
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(working_bar("server-probe-bar", palette))
                        .child(hint("Checking what kind of server this is…", palette))
                        .into_any_element()
                } else {
                    hint(
                        "Type the address you open in a browser, such as cloud.example.com. \
                         For other WebDAV servers, type the folder's address.",
                        palette,
                    )
                    .into_any_element()
                })
                .into_any_element(),
            Step::Nextcloud { .. } => {
                let option = |id: &'static str,
                              icon: IconName,
                              title: &'static str,
                              detail: &'static str,
                              primary: bool| {
                    div()
                        .id(id)
                        .test_support()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(if primary {
                            accent(palette)
                        } else {
                            border_c(palette)
                        })
                        .when(primary, |element| {
                            element.bg(config::mix(bg_main(palette), accent(palette), 0.07))
                        })
                        .cursor_pointer()
                        .hover(move |style| style.bg(bg_hover(palette)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(if primary {
                                    accent(palette)
                                } else {
                                    text_dim(palette)
                                })
                                .child(Icon::new(icon)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(text_main(palette))
                                        .child(title),
                                )
                                .child(hint(detail, palette)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(text_faint(palette))
                                .child(Icon::new(IconName::ChevronRight).small()),
                        )
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        option(
                            "server-browser",
                            IconName::ExternalLink,
                            "Sign in with your browser",
                            "Approve Drift on your server's page. Works with two-factor sign-in.",
                            true,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.server_dialog_submit(window, cx);
                        })),
                    )
                    .child(
                        option(
                            "server-app-password",
                            IconName::Lock,
                            "Use an app password",
                            "Create one in Nextcloud under Settings > Security.",
                            false,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.server_dialog_use_app_password(window, cx);
                        })),
                    )
                    .into_any_element()
            }
            Step::StartingBrowser | Step::Browser { .. } => {
                let waiting = matches!(step, Step::Browser { .. });
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .child(waiting_beacon(palette))
                    .child(
                        div()
                            .id("server-waiting-text")
                            .test_support()
                            .text_sm()
                            .text_color(text_main(palette))
                            .child(if waiting {
                                "Approve Drift in your browser"
                            } else {
                                "Opening your browser…"
                            }),
                    )
                    .child(hint(
                        "Drift signs in as soon as you grant access. The page works for 20 minutes.",
                        palette,
                    ))
                    .when(waiting, |element| {
                        element.child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_3()
                                .pt_1()
                                .child(
                                    div()
                                        .id("server-reopen-browser")
                                        .test_support()
                                        .text_xs()
                                        .text_color(accent(palette))
                                        .cursor_pointer()
                                        .hover(|style| style.underline())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.server_dialog_reopen_browser(cx);
                                        }))
                                        .child("Open the page again"),
                                )
                                .child(
                                    div()
                                        .id("server-copy-link")
                                        .test_support()
                                        .text_xs()
                                        .text_color(accent(palette))
                                        .cursor_pointer()
                                        .hover(|style| style.underline())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.server_dialog_copy_link(cx);
                                        }))
                                        .child("Copy link"),
                                ),
                        )
                    })
                    .into_any_element()
            }
            Step::Password { .. }
            | Step::Saving {
                from_browser: false,
            } => {
                let kind = model.password_kind();
                let cleartext = model.cleartext_warning().map(|warning| {
                    div()
                        .id("server-cleartext-warning")
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(config::mix(bg_main(palette), crate::warning(), 0.10))
                        .text_xs()
                        .text_color(text_main(palette))
                        .child(
                            div()
                                .flex_shrink_0()
                                .pt(px(1.0))
                                .text_color(crate::warning())
                                .child(Icon::new(IconName::TriangleAlert).small()),
                        )
                        .child(div().flex_1().min_w(px(0.0)).child(warning))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when_some(cleartext, |element, warning| element.child(warning))
                    .child(field_label("User name", palette))
                    .child(
                        Input::new(&dialog.login)
                            .disabled(busy)
                            .appearance(true)
                            .bordered(true),
                    )
                    .child(field_label(
                        if kind == AccountKind::Nextcloud {
                            "App password"
                        } else {
                            "Password"
                        },
                        palette,
                    ))
                    .child(
                        Input::new(&dialog.password)
                            .disabled(busy)
                            .appearance(true)
                            .bordered(true)
                            .mask_toggle(),
                    )
                    .child(if busy {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(working_bar("server-sign-in-bar", palette))
                            .child(hint("Signing in…", palette))
                            .into_any_element()
                    } else if kind == AccountKind::Nextcloud {
                        hint(
                            "In Nextcloud, open Settings > Security and create an app password \
                             for Drift. Drift keeps it in Windows Credential Manager.",
                            palette,
                        )
                        .into_any_element()
                    } else {
                        hint(
                            "Drift keeps the password in Windows Credential Manager.",
                            palette,
                        )
                        .into_any_element()
                    })
                    .into_any_element()
            }
            Step::Saving { .. } => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .py_4()
                .child(working_bar("server-finish-bar", palette))
                .child(hint("Signing in…", palette))
                .into_any_element(),
        };

        let error = model.error().map(|error| {
            div()
                .id("server-error")
                .test_support()
                .flex()
                .flex_row()
                .items_start()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(config::mix(bg_main(palette), danger(), 0.08))
                .text_sm()
                .text_color(danger())
                .child(
                    div()
                        .flex_shrink_0()
                        .pt(px(2.0))
                        .child(Icon::new(IconName::TriangleAlert).small()),
                )
                .child(div().flex_1().min_w(px(0.0)).child(error.to_string()))
                .with_animation(
                    SharedString::from(format!("server-error-{generation}-{}", error.len())),
                    motion::entrance_animation(),
                    |element, progress| element.opacity(progress),
                )
        });

        let (primary, primary_enabled) = match &step {
            Step::Address => ("Continue", true),
            Step::Probing => ("Checking…", false),
            Step::Nextcloud { .. } => ("Sign in with browser", true),
            Step::StartingBrowser | Step::Browser { .. } => ("Waiting…", false),
            Step::Password { .. } => ("Sign in", true),
            Step::Saving { .. } => ("Signing in…", false),
        };
        let can_go_back = !matches!(step, Step::Address);
        let cancel_label = match step {
            Step::Probing | Step::StartingBrowser | Step::Browser { .. } => "Cancel",
            _ if can_go_back => "Back",
            _ => "Cancel",
        };
        let step_key = match step {
            Step::Address | Step::Probing => "address",
            Step::Nextcloud { .. } => "nextcloud",
            Step::StartingBrowser | Step::Browser { .. } => "browser",
            Step::Password { .. } | Step::Saving { .. } => "password",
        };
        let card = modal_dialog::card("server-dialog", 460.0, cx, palette)
            .test_support()
            .child(modal_dialog::header(title, description, palette))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_4()
                    .pb_4()
                    .when_some(server_chip, |element, chip| element.child(chip))
                    .child(
                        div()
                            .id(SharedString::from(format!("server-step-{step_key}")))
                            .test_support()
                            .child(body)
                            .with_animation(
                                SharedString::from(format!("server-step-{step_key}-{generation}")),
                                motion::entrance_animation_at(motion::DURATION_SLOW),
                                |element, progress| {
                                    element.opacity(progress).ml(px((1.0 - progress) * 12.0))
                                },
                            ),
                    )
                    .when_some(error, |element, error| element.child(error)),
            )
            .child(
                modal_dialog::footer(palette)
                    .child(
                        modal_dialog::button(
                            "server-back",
                            cancel_label,
                            false,
                            true,
                            |this, window, cx| {
                                if this
                                    .servers
                                    .dialog
                                    .as_ref()
                                    .is_some_and(|dialog| dialog.model.step() == &Step::Address)
                                {
                                    this.close_server_dialog(window, cx);
                                } else {
                                    this.server_dialog_back(window, cx);
                                }
                            },
                            cx,
                            palette,
                        )
                        .test_support(),
                    )
                    .child(
                        modal_dialog::button(
                            "server-submit",
                            primary,
                            true,
                            primary_enabled,
                            |this, window, cx| this.server_dialog_submit(window, cx),
                            cx,
                            palette,
                        )
                        .test_support(),
                    ),
            )
            .with_animation(
                "server-dialog-enter",
                motion::entrance_animation(),
                |element, progress| {
                    element
                        .opacity(progress)
                        .mt(px(motion::entrance_offset(progress) * 2.0))
                },
            );
        Some(
            modal_dialog::backdrop(
                "server-dialog-backdrop",
                |this, window, cx| {
                    if this
                        .servers
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.model.dismissable())
                    {
                        this.close_server_dialog(window, cx);
                    }
                },
                cx,
            )
            .absolute()
            .inset_0()
            .child(card)
            .into_any_element(),
        )
    }

    pub(super) fn server_remove_el(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = self.palette;
        let confirm = self.servers.remove.as_ref()?;
        let pending = confirm.pending;
        let account = &confirm.account;
        let detail = match account.kind {
            AccountKind::Nextcloud => {
                "Drift forgets this server and its saved password, and asks the server to \
                 revoke Drift's app password. Files on the server are not touched."
            }
            AccountKind::Webdav => {
                "Drift forgets this server and its saved password. Files on the server are \
                 not touched."
            }
        };
        let kind = match account.kind {
            AccountKind::Nextcloud => portable_devices::DeviceKind::Nextcloud,
            AccountKind::Webdav => portable_devices::DeviceKind::WebDav,
        };
        let card = modal_dialog::card("server-remove-dialog", 420.0, cx, palette)
            .test_support()
            .child(modal_dialog::header(
                format!("Sign out of {}?", account.display_name),
                None,
                palette,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_4()
                    .pb_4()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .text_color(text_dim(palette))
                            .child(server_icon(kind).small())
                            .child(div().truncate().child(account.server_url.clone())),
                    )
                    .child(div().text_sm().text_color(text_dim(palette)).child(detail))
                    .when(pending, |element| {
                        element.child(working_bar("server-remove-bar", palette))
                    }),
            )
            .child(
                modal_dialog::footer(palette)
                    .child(
                        modal_dialog::button(
                            "server-remove-cancel",
                            "Cancel",
                            false,
                            !pending,
                            |this, window, cx| this.cancel_remove_server(window, cx),
                            cx,
                            palette,
                        )
                        .test_support(),
                    )
                    .child(
                        modal_dialog::button(
                            "server-remove-confirm",
                            if pending {
                                "Signing out…"
                            } else {
                                "Sign Out and Remove"
                            },
                            true,
                            !pending,
                            |this, window, cx| this.confirm_remove_server(window, cx),
                            cx,
                            palette,
                        )
                        .bg(danger())
                        .border_color(danger())
                        .test_support(),
                    ),
            )
            .with_animation(
                "server-remove-enter",
                motion::entrance_animation(),
                |element, progress| {
                    element
                        .opacity(progress)
                        .mt(px(motion::entrance_offset(progress) * 2.0))
                },
            );
        Some(
            modal_dialog::backdrop(
                "server-remove-backdrop",
                |this, window, cx| this.cancel_remove_server(window, cx),
                cx,
            )
            .absolute()
            .inset_0()
            .child(card)
            .into_any_element(),
        )
    }

    pub(super) fn server_menu_el(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (device_id, anchor) = self.servers.menu.as_ref()?;
        let can_sign_in = self.servers.manager.account_for_device(device_id).is_some();
        let options = [
            ("open", "Open", true, false),
            ("open-tab", "Open In New Tab", true, false),
            ("sign-in", "Sign In Again…", can_sign_in, false),
            ("remove", "Sign Out and Remove…", can_sign_in, true),
        ];
        let rows = options
            .into_iter()
            .map(|(action, label, enabled, destructive)| {
                div()
                    .id(SharedString::from(format!("server-menu-{action}")))
                    .test_support()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_color(if !enabled {
                        text_faint(self.palette)
                    } else if destructive {
                        danger()
                    } else {
                        text_main(self.palette)
                    })
                    .when(enabled, |element| {
                        element
                            .cursor_pointer()
                            .hover(|style| style.bg(bg_hover(self.palette)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.server_menu_action(action, window, cx);
                            }))
                    })
                    .child(label)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let x = f32::from(anchor.x).min((f32::from(window.bounds().size.width) - 220.0).max(0.0));
        let y = f32::from(anchor.y).min((f32::from(window.bounds().size.height) - 160.0).max(0.0));
        Some(
            overlay::dismiss_layer("server-menu-dismiss")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.servers.menu = None;
                    window.focus(&this.chrome.focus_handle, cx);
                    cx.notify();
                }))
                .child(
                    overlay::popup_surface("server-menu-popup")
                        .test_support()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(220.0))
                        .p_1()
                        .bg(bg_main(self.palette))
                        .border_1()
                        .border_color(border_c(self.palette))
                        .rounded_lg()
                        .shadow_lg()
                        .children(rows)
                        .with_animation(
                            "server-menu-enter",
                            motion::entrance_animation(),
                            move |element, progress| {
                                element
                                    .opacity(progress)
                                    .top(px(y + motion::entrance_offset(progress)))
                            },
                        ),
                )
                .into_any_element(),
        )
    }
}
