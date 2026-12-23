//! The user's prompts. Long ones fold.

use std::sync::LazyLock;

use boxxy_assets::image::{ThumbnailSpec, generate_thumbnail};
use boxxy_themes::type_scale;
use boxxy_viewer::media::{ATTACHMENT_SPEC, MediaState, lookup};
use boxxy_viewer::{
    CachedThumbnail, GalleryItem, LinkSafetyPolicy, StructuredViewerState, ViewerAction,
};
use rune::{Cursor, El, Pixels, SurfaceFit, Tx, el, row, text};

use super::rows::RowCx;
use super::{Disclosure, TimelineAction, ViewerPart};

/// Prompts with more lines than this fold.
const FOLD_OVER_LINES: usize = 12;
/// Lines a folded prompt shows.
const FOLDED_LINES: usize = 8;
const ATTACHMENT_SIZE: f32 = 56.0;

/// The part of a long prompt to show while it is folded.
fn folded(content: &str) -> Option<&str> {
    if content.lines().count() <= FOLD_OVER_LINES {
        return None;
    }
    let (end, _) = content.match_indices('\n').nth(FOLDED_LINES - 1)?;
    Some(&content[..end])
}

impl<F> RowCx<'_, F> {
    pub(super) fn user_body<S: 'static>(
        &self,
        content: &str,
        images: &[String],
        text_attachments: &[String],
    ) -> Vec<El>
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let mut body = Vec::new();
        if !images.is_empty() || !text_attachments.is_empty() {
            body.push(self.attachments(images, text_attachments));
        }
        if content.is_empty() {
            return body;
        }

        let fold = folded(content);
        let open = self.timeline.is_open(self.id, Disclosure::Prompt);
        let mut viewer = StructuredViewerState::new();
        viewer.set_markdown(fold.filter(|_| !open).unwrap_or(content));
        body.push(self.viewer_view(&viewer, ViewerPart::Body, self.body_width()));
        if fold.is_some() {
            let label = if open {
                "Show less".to_string()
            } else {
                format!("Show all {} lines", content.lines().count())
            };
            body.push(
                self.toggle(Disclosure::Prompt, &label).child(
                    text(label)
                        .font(self.tok.scaled(type_scale::em(0.86, 600.0)))
                        .color(self.tok.window_fg.alpha(0.70)),
                ),
            );
        }
        body
    }

    /// Small squares for what was sent along with a prompt. Pictures open in the lightbox.
    pub(super) fn attachments<S: 'static>(&self, images: &[String], texts: &[String]) -> El
    where
        F: Fn(&mut S, TimelineAction, &mut Tx) + Clone + 'static,
    {
        let items: Vec<GalleryItem> = images
            .iter()
            .enumerate()
            .map(|(i, path)| GalleryItem {
                url: path.clone(),
                title: format!("Image {}", i + 1),
                alt: String::new(),
                caption: None,
            })
            .collect();
        let pictures = items.iter().enumerate().map(|(i, item)| {
            let (id, on_action, all) = (self.id, self.on_action.clone(), items.clone());
            let square = self.square(format!("{}-image-{i}", id.key()), &item.title);
            let policy = LinkSafetyPolicy::LocalAndWeb;
            let square = match lookup(&item.url, ATTACHMENT_SPEC, policy) {
                MediaState::Ready(thumb) => square.pixels_fit(&thumb.pixels, SurfaceFit::Fill),
                MediaState::Loading => square,
                MediaState::Failed => square.child(
                    text(&item.title)
                        .font(self.tok.scaled(type_scale::CAPTION))
                        .color(self.tok.card_fg.alpha(0.70)),
                ),
            };
            square
                .role("button")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    let open = ViewerAction::OpenImages {
                        items: all.clone(),
                        index: i,
                    };
                    on_action(s, TimelineAction::Viewer(id, ViewerPart::Body, open), tx);
                })
        });
        let files = texts.iter().enumerate().map(|(i, label)| {
            let label = if label.trim().is_empty() {
                format!("File {}", i + 1)
            } else {
                label.clone()
            };
            let square = self.square(format!("{}-file-{i}", self.id.key()), &label);
            match TEXT_ICON.as_ref() {
                Some(icon) => square.child(el().size(32.0, 32.0).pixels_fit(icon, SurfaceFit::Fit)),
                None => square,
            }
        });
        row()
            .w_full()
            .gap(6.0)
            .flex_wrap()
            .children(pictures)
            .children(files)
    }

    fn square(&self, key: String, label: &str) -> El {
        el().key(key)
            .label(label)
            .help(label)
            .size(ATTACHMENT_SIZE, ATTACHMENT_SIZE)
            .radius(8.0)
            .center()
            .fill(self.tok.card_bg)
            .border(1.0, self.tok.ink_border)
    }
}

/// The picture for files that are sent as text.
static TEXT_ICON: LazyLock<Option<Pixels>> = LazyLock::new(|| {
    let bytes = boxxy_gpa::png_asset("text_attachment")?;
    let thumb = generate_thumbnail(bytes, ThumbnailSpec::new(96, 96)).ok()?;
    Some(CachedThumbnail::from(thumb).pixels)
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_prompts_fold() {
        let lines = |n: usize| {
            (1..=n)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(folded(&lines(12)), None);
        assert_eq!(folded(&lines(13)), Some(lines(8).as_str()));
    }
}
