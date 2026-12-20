//! Controls that sit on an image: the capture preview's note, its play mark
//! and the buttons it shows under the pointer.

use rune::{El, Tx, row};

use super::{
    INK, INK_SOFT, MEDIUM, RADIUS_FULL, RADIUS_LG, Symbol, SymbolWeight, TEXT_2XS, TEXT_HINT,
    WHITE, alpha, drop_shadow, interactive, label, over_shadow, rgb, ring, with_shadows,
};

/// The side of an [`image_round_button`] and the height of an
/// [`image_button`].
pub(crate) const IMAGE_ROUND_BUTTON: f32 = 24.0;
pub(crate) const IMAGE_BUTTON_HEIGHT: f32 = 28.0;
/// The side of a [`play_badge`].
pub(crate) const PLAY_BADGE: f32 = 40.0;

/// A note over an image: a dark pill with a check and `title` ("Copied").
/// More opaque than Electron's black at 55% with a backdrop blur.
pub(crate) fn image_chip(title: impl Into<String>) -> El {
    let title = title.into();
    row()
        .role("status")
        .label(title.clone())
        .items_center()
        .gap(4.0)
        .radius(RADIUS_FULL)
        .fill(alpha(0x000000, 0.65))
        .px(8.0)
        .py(2.0)
        .child(
            Symbol::new("checkmark")
                .size(9.0)
                .color(rgb(WHITE))
                .weight(SymbolWeight::Bold)
                .el(),
        )
        .child(label(title, TEXT_2XS, MEDIUM, rgb(WHITE)).a11y_hidden())
}

/// The mark of a recording over its poster: a dark disc with a play symbol.
pub(crate) fn play_badge() -> El {
    row()
        .size(PLAY_BADGE, PLAY_BADGE)
        .center()
        .radius(RADIUS_FULL)
        .fill(alpha(0x000000, 0.55))
        .a11y_hidden()
        .child(Symbol::new("play.fill").size(15.0).color(rgb(WHITE)).el())
}

/// A round white button over an image, `symbol` in ink-soft: the preview's
/// close button. `title` is what it says to assistive tools.
pub(crate) fn image_round_button<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    symbol: &'static str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let shadow = 0.1;
    let face = row()
        .key(key.into())
        .role("button")
        .label(title.into())
        .size(IMAGE_ROUND_BUTTON, IMAGE_ROUND_BUTTON)
        .center()
        .radius(RADIUS_FULL)
        .fill(over_shadow(alpha(WHITE, 0.96), shadow));
    interactive(with_shadows(face, [drop_shadow(1.0, 3.0, shadow)]))
        .on_press(on_press)
        .child(
            Symbol::new(symbol)
                .size(9.0)
                .color(rgb(INK_SOFT))
                .weight(SymbolWeight::Bold)
                .el(),
        )
}

/// A white button over an image, [`IMAGE_BUTTON_HEIGHT`] high, for an
/// [`image_button_row`], which draws its shadow.
pub(crate) fn image_button<S: 'static>(
    key: impl Into<String>,
    title: impl Into<String>,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let title = title.into();
    // What the hairline and the blurred shadow put behind the face, about:
    // the shadow is weaker towards the top.
    let shadow = 0.15;
    let face = image_button_slot()
        .key(key.into())
        .role("button")
        .label(title.clone())
        .center()
        .fill(over_shadow(alpha(WHITE, 0.97), shadow));
    interactive(face)
        .on_press(on_press)
        .child(label(title, TEXT_HINT, MEDIUM, rgb(INK)).a11y_hidden())
}

/// [`image_button`]s along an image, 6 pt apart, sharing the row's width
/// equally whatever they say. Their shadows lie under every face, as GPUI
/// painted them: a button's shadow does not shade its neighbour.
pub(crate) fn image_button_row(buttons: Vec<El>) -> El {
    const GAP: f32 = 6.0;
    let shadows = buttons.iter().map(|_| {
        with_shadows(
            image_button_slot(),
            [ring(0.1), drop_shadow(2.0, 6.0, 0.12)],
        )
    });
    row()
        .gap(GAP)
        .child(
            row()
                .key("shadows")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .gap(GAP)
                .a11y_hidden()
                .children(shadows),
        )
        .children(buttons)
}

/// One button's place in an [`image_button_row`].
fn image_button_slot() -> El {
    row()
        .h(IMAGE_BUTTON_HEIGHT)
        .grow(1.0)
        .flex_basis(0.0)
        .radius(RADIUS_LG)
}

#[cfg(test)]
mod tests {
    use rune::{Cx, El, Env, Runtime, el};

    use super::*;

    #[derive(Default)]
    struct Pressed(Vec<&'static str>);

    fn view(_: &Pressed, _: &mut Cx<Pressed>) -> El {
        el().w_full()
            .h_full()
            .child(image_chip("Copied").key("chip").absolute(8.0, 8.0))
            .child(play_badge().key("play").absolute(104.0, 40.0))
            .child(
                image_round_button("close", "Close", "xmark", |s: &mut Pressed, _| {
                    s.0.push("close");
                })
                .absolute(216.0, 8.0),
            )
            .child(
                image_button_row(vec![
                    image_button("edit", "Edit", |s: &mut Pressed, _| s.0.push("edit")),
                    image_button("copy-text", "Copy text", |s: &mut Pressed, _| {
                        s.0.push("copy-text");
                    }),
                ])
                .key("bar")
                .pin(Some(8.0), None, Some(8.0), Some(8.0)),
            )
    }

    fn runtime() -> Runtime<Pressed> {
        let mut runtime = Runtime::new(
            Pressed::default(),
            view,
            (248.0, 147.0),
            Env::new(false, 2.0),
        );
        runtime.frame(0.0);
        runtime
    }

    #[test]
    fn the_chip_hugs_its_note_and_the_badge_and_close_button_are_discs() {
        let runtime = runtime();
        let (chip, _) = runtime.presented("chip").unwrap();
        // 2 pt above and below one line of 10.5 pt text.
        let line = crate::desktop_ui::line_height(TEXT_2XS);
        assert!((chip[3] - (line + 4.0)).abs() < 0.01, "{chip:?}");
        // The check, 4 pt, "Copied", and 8 pt at each end.
        assert!(chip[2] > 50.0 && chip[2] < 70.0, "{chip:?}");
        let (play, _) = runtime.presented("play").unwrap();
        assert_eq!((play[2], play[3]), (PLAY_BADGE, PLAY_BADGE));
        let (close, _) = runtime.presented("close").unwrap();
        assert_eq!(
            (close[2], close[3]),
            (IMAGE_ROUND_BUTTON, IMAGE_ROUND_BUTTON)
        );
    }

    #[test]
    fn image_buttons_share_their_row_equally_whatever_they_say() {
        let mut runtime = runtime();
        let (edit, _) = runtime.presented("edit").unwrap();
        let (copy, _) = runtime.presented("copy-text").unwrap();
        // 248 less 8 at each side and the 6 pt gap, halved.
        assert_eq!(edit, [8.0, 111.0, 113.0, IMAGE_BUTTON_HEIGHT]);
        assert_eq!(copy, [127.0, 111.0, 113.0, IMAGE_BUTTON_HEIGHT]);
        // Both shadows are drawn before either face.
        let (shadows, _) = runtime.presented("bar/shadows").unwrap();
        assert_eq!(shadows, [8.0, 111.0, 232.0, IMAGE_BUTTON_HEIGHT]);

        runtime.click("copy-text");
        runtime.click("close");
        runtime.frame(1.0 / 60.0);
        assert_eq!(runtime.state.0, ["copy-text", "close"]);
        let tree = format!("{:?}", runtime.accessibility_json());
        for said in ["Edit", "Copy text", "Close", "Copied"] {
            assert!(tree.contains(said), "{said} is missing from {tree}");
        }
    }
}
