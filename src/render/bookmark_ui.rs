//! The address field's bookmark button and the icon that flies from it to the
//! sidebar when a bookmark is added.

use super::panel_layout::{address_button, bounds_tracker};
use super::*;
use crate::app_assets::BOOKMARK_FILL_PATH;
use crate::recent_locations::same_bookmark_path;

/// Resting size of the button's icon, matching the neighbouring small icons.
const BUTTON_ICON: f32 = 14.0;
/// Size of the icon while it flies.
const FLIGHT_ICON: f32 = 16.0;

impl Drift {
    /// The button at the right end of a panel's address field, or `None` where
    /// the folder cannot be bookmarked.
    pub(super) fn bookmark_button(
        &self,
        id: PanelId,
        bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let path = self.bookmark_target(id)?;
        let bookmarked = self.is_bookmarked(&path);
        let (scale, opacity) = self
            .chrome
            .bookmark_motion
            .as_ref()
            .filter(|motion| {
                same_bookmark_path(&motion.path.to_string_lossy(), &path.to_string_lossy())
            })
            .map_or((1.0, 1.0), |motion| motion.pop());
        let icon = if bookmarked {
            Icon::empty().path(BOOKMARK_FILL_PATH)
        } else {
            Icon::new(IconName::Bookmark)
        };
        let label = if bookmarked {
            "Remove bookmark"
        } else {
            "Bookmark this folder"
        };
        let element = address_button(SharedString::from(format!("p{id}-bookmark")), self.palette)
            .test_support()
            .relative()
            .mr(px(4.0))
            .child(bounds_tracker(bounds))
            .text_color(if bookmarked {
                accent(self.palette)
            } else {
                text_faint(self.palette)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.active = id;
                if let Some(path) = this.bookmark_target(id) {
                    this.toggle_bookmark(&path, cx);
                }
                cx.notify();
            }))
            .child(icon.with_size(px(BUTTON_ICON * scale)).opacity(opacity));
        Some(
            self.control_tip(element, label, "bookmark.toggle")
                .into_any_element(),
        )
    }

    /// The bookmark icon travelling from the button to the sidebar, as an
    /// overlay positioned in window coordinates. Nothing is drawn until both
    /// ends are measured, and nothing at all when the sidebar is hidden.
    pub(crate) fn bookmark_flight(&self) -> Option<AnyElement> {
        let motion = self.chrome.bookmark_motion.as_ref()?;
        let flight = motion.flight()?;
        if !self.settings.quick_access_visible || self.sidebar_state.display_width < 1.0 {
            return None;
        }
        let start = self.bookmark_button_bounds(&motion.path)?;
        let row_expected = !self.sidebar_state.hide_bookmarks && self.sidebar.text().is_empty();
        let end = if row_expected {
            self.layout_cache.sidebar_new_bookmark_bounds.get()?
        } else {
            self.layout_cache.sidebar_bookmarks_bounds.get()?
        };
        let from = start.center();
        let to = if self.sidebar_state.collapsed {
            end.center()
        } else {
            let indent = if row_expected {
                SIDEBAR_CHILD_INDENT
            } else {
                0.0
            };
            point(end.left() + px(indent + 14.0), end.center().y)
        };
        let size = FLIGHT_ICON * flight.scale;
        let x = from.x + (to.x - from.x) * flight.along;
        let y = from.y + (to.y - from.y) * flight.along - px(flight.lift);
        Some(
            div()
                .id(("bookmark-flight", motion.toggle))
                .absolute()
                .left(x - px(size / 2.0))
                .top(y - px(size / 2.0))
                .text_color(accent(self.palette))
                .child(
                    Icon::empty()
                        .path(BOOKMARK_FILL_PATH)
                        .with_size(px(size))
                        .opacity(flight.opacity),
                )
                .into_any_element(),
        )
    }

    /// Where the bookmark button of a panel showing `path` was painted.
    fn bookmark_button_bounds(&self, path: &Path) -> Option<Bounds<Pixels>> {
        let key = path.to_string_lossy();
        std::iter::once(self.active)
            .chain(self.panels.keys().copied())
            .filter(|id| {
                self.bookmark_target(*id)
                    .is_some_and(|target| same_bookmark_path(&target.to_string_lossy(), &key))
            })
            .find_map(|id| self.layout_cache.measures(id).bookmark_button_bounds.get())
    }
}
