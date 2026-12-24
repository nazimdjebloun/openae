//! Pasting into the composer. Copied files are attached, and so is a copied
//! picture, once it is a file: agents are told paths.

use std::io::Cursor;

use gpui_kit::{ClipboardEntry, Image, ImageFormat};

use super::*;

impl ChatPanel {
    /// Attaches what was copied, unless it is text. That is pasted as always,
    /// also when a picture of it came along, as from a spreadsheet; but links
    /// to tabs and chats are pasted as the tabs themselves.
    pub(super) fn paste(
        &mut self,
        _: &Paste,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(copied) = cx.read_from_clipboard() else {
            return;
        };
        let links = TabLink::read_all(&copied.text().unwrap_or_default());
        if !links.is_empty() {
            cx.stop_propagation();
            self.add_links(links, window, cx);
            return;
        }
        // An answer to a question is typed in here as well.
        if !self.focus.is_focused(window) {
            return;
        }
        let (mut files, mut picture, mut words) = (Vec::new(), None, false);
        for entry in copied.into_entries() {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => files.extend_from_slice(paths.paths()),
                ClipboardEntry::Image(image) => picture = picture.or(Some(image)),
                ClipboardEntry::String(text) => words |= !text.text().trim().is_empty(),
            }
        }
        if !files.is_empty() {
            cx.stop_propagation();
            self.add_attachments(files, cx);
        } else if let Some(picture) = picture.filter(|_| !words) {
            cx.stop_propagation();
            self.attach_picture(picture, window, cx);
        }
    }

    /// Attaches a picture that is no file yet. Its card is there at once; the
    /// file is written in the background, and sending waits for it.
    fn attach_picture(
        &mut self,
        picture: Image,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let ending = ending(picture.format());
        // Its file is named after its bytes, which takes a moment. Until then
        // the card goes by this, where nothing is.
        let name = format!("{:016x}{:x}.{ending}", picture.id(), picture.bytes().len(),);
        let Some(path) = host::pictures::place(&name) else {
            not_attached(window, cx);
            return;
        };
        if self.attachments.iter().any(|a| a.chip.path == path) {
            return;
        }
        if self.attachments.len() >= MAX_ATTACHMENTS {
            let words = format!("A message can carry {MAX_ATTACHMENTS} files at most.");
            window.push_notification(Notification::warning(words).autohide(true), cx);
            return;
        }
        self.attachments.push(Attached {
            saving: true,
            ..Attached::named(path.clone())
        });
        self.keep_draft(cx);
        cx.notify();
        let saved = cx.background_spawn(async move {
            agent::images::keep_bytes(as_file(picture)?, ending)
                .log_err("chat", "keep a pasted picture")
                .flatten()
                .map(Attached::read)
        });
        let id = self.conversation_id.clone();
        let db = self.store.read(cx).database();
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            let tab = this.update_in(cx, |this, window, cx| {
                this.picture_saved(&path, saved.clone(), window, cx);
            });
            // The tab was closed meanwhile, and its draft still has the card.
            if tab.is_err() {
                cx.update(|_, cx| drafts::picture_saved(&id, &path, saved, &db, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn picture_saved(
        &mut self,
        path: &std::path::Path,
        saved: Option<Attached>,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        // It may have been taken out meanwhile.
        if settle(&mut self.attachments, path, saved.as_ref()) {
            if saved.is_none() {
                // Not without the picture.
                self.send_when_saved = false;
                not_attached(window, cx);
            }
            self.keep_draft(cx);
            cx.notify();
        }
        if self.send_when_saved && !self.saving() {
            self.send_when_saved = false;
            let conversation_id = self.conversation_id.clone();
            self.submit(&conversation_id, window, cx);
        }
    }

    /// Whether a pasted picture is still being written.
    pub(super) fn saving(&self) -> bool {
        self.attachments.iter().any(|attached| attached.saving)
    }
}

/// Puts the picture that was `saved` in place of its card, which went by
/// `path`, or takes that out when it couldn't be, or is attached already.
/// Whether the card was still there.
pub(in crate::chat) fn settle(
    attachments: &mut Vec<Attached>,
    path: &std::path::Path,
    saved: Option<&Attached>,
) -> bool {
    let Some(at) = attachments
        .iter()
        .position(|a| a.saving && a.chip.path == path)
    else {
        return false;
    };
    match saved {
        Some(saved)
            if !attachments
                .iter()
                .any(|a| !a.saving && a.chip.path == saved.chip.path) =>
        {
            attachments[at] = saved.clone();
        }
        _ => {
            attachments.remove(at);
        }
    }
    true
}

fn not_attached(window: &mut gpui_kit::Window, cx: &mut App) {
    let words = "That picture couldn't be attached. Save it as a file and attach that.";
    window.push_notification(Notification::warning(words).autohide(true), cx);
}

/// What the file of a copied picture ends with. Agents can't read the formats
/// left out, so those become PNGs.
fn ending(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Svg => "svg",
        _ => "png",
    }
}

/// The picture as the file [`ending`] promises. `None` when it can't be read.
fn as_file(picture: Image) -> Option<Vec<u8>> {
    let format = match picture.format() {
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::Ico => image::ImageFormat::Ico,
        ImageFormat::Pnm => return None,
        _ => return Some(picture.bytes),
    };
    let mut png = Cursor::new(Vec::new());
    image::load_from_memory_with_format(&picture.bytes, format)
        .and_then(|picture| picture.write_to(&mut png, image::ImageFormat::Png))
        .log_err("chat", "read a pasted picture")?;
    Some(png.into_inner())
}
