//! The head of Settings › About, with the website's card: the emblem, which a click turns over to Himeko's
//! portrait and back. GPUI draws no 3D turn, so the card narrows to an edge and widens again,
//! showing the other face from the middle on; a spring carries it, so a click halfway turns it
//! back from where it is. Hovered, it leans a little, as the website's does.

use std::f32::consts::PI;
use std::sync::{Arc, LazyLock};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnimationExt as _, AnyElement, Context, FontWeight, Image, ImageFormat, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, SharedString, SpringAnimation, SpringConfig, SpringPlayback,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img, px,
};

use super::SettingsWindow;

/// The faces, 256 px for a sharp 128 px card (made by scripts/make-icons.sh).
static EMBLEM: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../../../icon/about/emblem.png").to_vec()))
});
static HIMEKO: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../../../icon/about/himeko.png").to_vec()))
});

const SIZE: f32 = 128.;
/// How far a hovered card leans, in degrees (the website's 14).
const LEAN: f32 = 14.;
/// Critically damped: no bounce, quick at first and slow to settle, in about 0.7 s like the
/// website's turn.
const SPRING: SpringConfig = SpringConfig::new(90., 19., 1.);

/// The head of the About page, as the website's: the card, centred, over the app's name and
/// version (which the page's rows then leave out).
pub(super) fn header(ui: &SettingsWindow, cx: &mut Context<SettingsWindow>) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    div()
        .pt_2()
        .pb_4()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(card(ui, cx))
        .child(div().pt_3().text_xl().font_weight(FontWeight::SEMIBOLD).child("HimekoGit"))
        .child(
            div()
                .text_sm()
                .text_color(muted)
                .child(SharedString::from(format!("Version {}", crate::updater::version()))),
        )
        .into_any_element()
}

/// The card that turns over.
fn card(ui: &SettingsWindow, cx: &mut Context<SettingsWindow>) -> AnyElement {
    let turned = if ui.card_turned { 180. } else { 0. };
    let lean = if !ui.card_hovered {
        0.
    } else if ui.card_turned {
        -LEAN
    } else {
        LEAN
    };
    let spring = SpringAnimation::new(SPRING).to(turned + lean).playback(if cx.reduce_motion() {
        SpringPlayback::Completed
    } else {
        SpringPlayback::Running
    });
    let face = div().h(px(SIZE)).flex_none().with_spring("about-card-turn", spring, |face, degrees: f32| {
        let cos = (degrees * PI / 180.).cos();
        let image = if cos >= 0. { EMBLEM.clone() } else { HIMEKO.clone() };
        // Fill: the face narrows, as a turning card does, rather than shrinking whole.
        face.w(px(SIZE * cos.abs())).child(img(image).size_full().object_fit(ObjectFit::Fill))
    });
    div()
        .id("about-card")
        .size(px(SIZE))
        .flex()
        .justify_center()
        .cursor_pointer()
        .child(face)
        .on_click(cx.listener(|this, _, _, cx| {
            this.card_turned = !this.card_turned;
            cx.notify();
        }))
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            this.card_hovered = *hovered;
            cx.notify();
        }))
        .tooltip(|window, cx| {
            Tooltip::new("Turn it over to meet Himeko, the little princess HimekoGit is named after").build(window, cx)
        })
        .into_any_element()
}
