//! Text that can be selected and copied as it is shown. GPUI Kit's `SelectableText` refuses any
//! selection once the text is cut short with "…" (what it shows is no longer its text); this one
//! selects and copies the text shown, the "…" included, so a copy is what was highlighted.

use gpui_kit::base::{TextSelectionHandle, TextSelectionRegistration, TextSelectionRun};
use gpui_kit::{
    App, BorderStyle, Bounds, Corners, Edges, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, LayoutId, PaintQuad, Pixels, Point, SharedString, StyledText, Subscription, TextLayout, Window,
    transparent_black,
};

pub struct VisibleText {
    id: ElementId,
    text: SharedString,
    styled_text: StyledText,
}

impl VisibleText {
    /// `id` must stay the same from frame to frame: the selection is kept under it.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self { id: id.into(), styled_text: StyledText::new(text.clone()), text }
    }
}

/// What the element keeps between frames.
struct Kept {
    handle: TextSelectionHandle,
    // A drag changes the selection without a frame of its own.
    _refresh: Subscription,
}

impl Element for VisibleText {
    type RequestLayoutState = TextSelectionHandle;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TextSelectionHandle) {
        let text = self.text.clone();
        let handle =
            window.with_element_state(global_id.expect("VisibleText has an id"), |kept: Option<Kept>, window| {
                let kept = kept.unwrap_or_else(|| {
                    let handle = TextSelectionHandle::new(text, cx);
                    let refresh = handle.refresh_window_on_change(window, cx);
                    Kept { handle, _refresh: refresh }
                });
                (kept.handle.clone(), kept)
            });
        let (layout_id, ()) = self.styled_text.request_layout(global_id, inspector_id, window, cx);
        (layout_id, handle)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut TextSelectionHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.styled_text.prepaint(global_id, inspector_id, bounds, &mut (), window, cx);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_text_bounds(vec![bounds])
            .with_rendered_element(handle, window, cx);
        handle.register(registration, window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut TextSelectionHandle,
        _: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.styled_text.layout().clone();
        // The text as laid out: cut short with "…" when it does not fit.
        let shown = SharedString::from(layout.text());
        let projection = handle.update_runs(&[TextSelectionRun::new(shown, layout.clone(), bounds)], cx);
        let color = gpui_kit::base::Theme::global(cx).tokens.colors.selection;
        for range in projection.ranges().iter().flatten() {
            paint_selection(&layout, range.start, range.end, color, window);
        }
        self.styled_text.paint(global_id, inspector_id, bounds, &mut (), &mut (), window, cx);
    }
}

/// The highlight behind `start..end` of a one-line layout.
fn paint_selection(layout: &TextLayout, start: usize, end: usize, color: gpui_kit::Hsla, window: &mut Window) {
    let (Some(start), Some(end)) = (layout.position_for_index(start), layout.position_for_index(end)) else {
        return;
    };
    window.paint_quad(PaintQuad {
        bounds: Bounds::from_corners(start, Point::new(end.x, start.y + layout.line_height())),
        background: color.into(),
        corner_radii: Corners::default(),
        border_widths: Edges::default(),
        border_color: transparent_black(),
        border_style: BorderStyle::default(),
    });
}
