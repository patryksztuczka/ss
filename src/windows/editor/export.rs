//! What leaves the editor: Copy, Save, Save As… and the footer that holds
//! them. The PNG is composed and written off the UI thread; the clipboard
//! goes through `root.shell`.

use std::path::PathBuf;

use rune::{El, FileDialogOptions, Tx, el, row};

use super::collage_mode::Arrangement;
use super::stage::Subject;
use super::{FOOTER_HEIGHT, notify};
use crate::actions::{self, Folder};
use crate::app::Root;
use crate::desktop_ui::{ButtonVariant, MUTED, REGULAR, SPACE_2, TEXT_SM, button, label, rgb};
use crate::paths::tildify;
use crate::settings::EditorStyle;
use crate::windows;

/// A collage that has joined the history: its style and arrangement.
pub(super) type Kept = (EditorStyle, Arrangement);

/// The footer: the three actions and the zoom the composition is shown at.
pub(super) fn footer(zoom: f32) -> El {
    row()
        .key("footer")
        .h(FOOTER_HEIGHT)
        .w_full()
        .items_center()
        .gap(SPACE_2)
        .px(20.0)
        .child(button(
            "copy",
            "Copy",
            ButtonVariant::Primary,
            Some("⌘C"),
            copy,
        ))
        .child(button(
            "save",
            "Save",
            ButtonVariant::Ghost,
            Some("⌘S"),
            save,
        ))
        .child(button(
            "save-as",
            "Save As…",
            ButtonVariant::Ghost,
            Some("⇧⌘S"),
            save_as,
        ))
        .child(el().grow(1.0))
        .child(
            label(
                format!("Double-click the background to copy & close · {zoom}%"),
                TEXT_SM,
                REGULAR,
                rgb(MUTED),
            )
            .key("zoom"),
        )
}

/// What the window `tx` runs in would export now.
struct Export {
    window: String,
    subject: Subject,
    style: EditorStyle,
    /// For a collage, what to remember once it has joined the history.
    kept: Option<Kept>,
}

fn export(root: &Root, tx: &Tx) -> Option<Export> {
    let window = tx.window_key()?.to_owned();
    let editor = root.windows.editor.editors.get(&window)?;
    let subject = editor.subject()?;
    let style = editor.style.clone();
    let kept = match &subject {
        Subject::Single { .. } => None,
        Subject::Collage(parts) => Some((style.clone(), parts.arrangement())),
    };
    Some(Export {
        window,
        subject,
        style,
        kept,
    })
}

/// A collage that was copied or saved becomes a capture, once per
/// arrangement; also when its window closed before the export was done.
fn keep(root: &mut Root, window: &str, kept: Option<Kept>, png: Vec<u8>) {
    let Some(kept) = kept else {
        return;
    };
    if let Some(editor) = root.windows.editor.editors.get_mut(window) {
        if editor.kept.as_ref() == Some(&kept) {
            return;
        }
        editor.kept = Some(kept);
    }
    actions::add_image(root, png);
}

/// ⌘C and the Copy button: the composition goes to the clipboard.
pub(super) fn copy(root: &mut Root, tx: &mut Tx) {
    copy_image(root, tx, false);
}

/// A double-click on the stage's backdrop: copy, then close the window.
pub(super) fn copy_and_close(root: &mut Root, tx: &mut Tx) {
    copy_image(root, tx, true);
}

fn copy_image(root: &mut Root, tx: &mut Tx, close: bool) {
    let Some(Export {
        window,
        subject,
        style,
        kept,
    }) = export(root, tx)
    else {
        return;
    };
    root.spawn(
        "editor-copy",
        move || {
            subject
                .export_png(&style)
                .map_err(|error| error.to_string())
        },
        move |root, png, _| {
            let copied = png.and_then(|png| {
                root.shell.copy_png(&png)?;
                Ok(png)
            });
            match copied {
                Ok(png) => {
                    keep(root, &window, kept, png);
                    if close {
                        close_window(root, &window);
                    } else {
                        notify(root, &window, "Image copied");
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "could not copy the image");
                    notify(root, &window, "Could not copy the image");
                }
            }
        },
    );
}

/// Closes an editor from outside its own handlers. `ss preview`'s window is
/// not in the registry and stays.
fn close_window(root: &mut Root, window: &str) {
    windows::close(root, window);
}

/// `ss <date> at <time>.png`, as macOS names its screenshots.
fn file_name() -> String {
    format!(
        "{}.png",
        crate::capture_store::timestamp_name("ss", &jiff::Zoned::now())
    )
}

/// ⌘S: writes the composition to the images folder.
pub(super) fn save(root: &mut Root, tx: &mut Tx) {
    let Some(export) = export(root, tx) else {
        return;
    };
    let path = actions::folder(root, Folder::Images).join(file_name());
    write(root, export, path);
}

/// ⇧⌘S: asks where to write it.
pub(super) fn save_as(root: &mut Root, tx: &mut Tx) {
    if export(root, tx).is_none() {
        return;
    }
    let directory = actions::folder(root, Folder::Images);
    // The panel opens in the folder only if it exists.
    if let Err(error) = std::fs::create_dir_all(&directory) {
        tracing::warn!(%error, directory = %directory.display(), "could not create the images folder");
    }
    let options = FileDialogOptions {
        directory: Some(directory),
        file_name: Some(file_name()),
        filters: vec![("PNG image".into(), vec!["png".into()])],
        ..FileDialogOptions::default()
    };
    tx.save_file(options, |root: &mut Root, chosen, tx: &mut Tx| {
        let path = match chosen {
            Ok(Some(path)) => with_png_extension(path),
            Ok(None) => return,
            Err(error) => return tracing::error!(?error, "the save panel failed"),
        };
        // What the window shows now: the panel may have been open a while.
        if let Some(export) = export(root, tx) {
            write(root, export, path);
        }
    });
}

fn write(root: &mut Root, export: Export, path: PathBuf) {
    let Export {
        window,
        subject,
        style,
        kept,
    } = export;
    let target = path.clone();
    root.spawn(
        "editor-save",
        move || {
            let png = subject.export_png(&style)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, &png)?;
            Ok::<_, color_eyre::Report>(png)
        },
        move |root, written, _| match written {
            Ok(png) => {
                keep(root, &window, kept, png);
                notify(root, &window, format!("Saved to {}", tildify(&path)));
            }
            Err(error) => {
                tracing::error!(%error, path = %path.display(), "could not save the image");
                notify(root, &window, "Could not save the image");
            }
        },
    );
}

/// Save As may drop the extension; the file is a PNG either way.
fn with_png_extension(path: PathBuf) -> PathBuf {
    match path.extension() {
        Some(extension) if extension.eq_ignore_ascii_case("png") => path,
        _ => {
            let mut name = path
                .file_name()
                .map(|name| name.to_os_string())
                .unwrap_or_default();
            name.push(".png");
            path.with_file_name(name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_as_forces_png() {
        let png = |path: &str| with_png_extension(PathBuf::from(path));
        assert_eq!(png("/tmp/shot"), PathBuf::from("/tmp/shot.png"));
        assert_eq!(png("/tmp/shot.png"), PathBuf::from("/tmp/shot.png"));
        assert_eq!(png("/tmp/shot.PNG"), PathBuf::from("/tmp/shot.PNG"));
        assert_eq!(png("/tmp/shot.jpg"), PathBuf::from("/tmp/shot.jpg.png"));
    }
}
