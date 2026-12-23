//! Post-processing pass that coalesces media lists and consecutive image runs into
//! responsive `ContentBlock::ImageGallery` blocks with a zero-allocation fast path.

use super::blocks::{ContentBlock, GalleryItem, ListItem};
use super::markdown::strip_pango_markup;

/// Fast-path guard: returns `false` in O(blocks) without allocating or cloning when
/// the parsed document has no `Image`, `ImageGallery`, or media-list candidates.
#[must_use]
pub(crate) fn may_have_gallery_candidates(blocks: &[ContentBlock]) -> bool {
    for block in blocks {
        match block {
            ContentBlock::Image { .. } | ContentBlock::ImageGallery { .. } => return true,
            ContentBlock::Blockquote(inner) => {
                if may_have_gallery_candidates(inner) {
                    return true;
                }
            }
            ContentBlock::List { items, .. } => {
                for item in items {
                    if may_have_gallery_candidates(&item.blocks)
                        || item_may_contain_media_path(item)
                    {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn item_may_contain_media_path(item: &ListItem) -> bool {
    if item.checked.is_some() || item.blocks.is_empty() || item.blocks.len() > 3 {
        return false;
    }
    item.blocks.iter().any(|b| match b {
        ContentBlock::Paragraph(m) | ContentBlock::Heading { markup: m, .. } => {
            m.len() <= 240 && (m.contains('/') || m.contains("file://"))
        }
        _ => false,
    })
}

/// Post-processes the parsed block tree to coalesce:
/// 1. Lists whose items are images (with optional short heading/caption paragraphs) into `ImageGallery`.
/// 2. Top-level sequences of images—including `(Heading/Paragraph caption + Image [+ filename])`—into
///    a single responsive `ImageGallery`.
pub(crate) fn coalesce_image_galleries(blocks: Vec<ContentBlock>) -> Vec<ContentBlock> {
    let mut pass1 = Vec::with_capacity(blocks.len());

    for block in blocks {
        match block {
            ContentBlock::List {
                ordered,
                start,
                items,
            } => {
                if let Some(gallery_items) = try_extract_gallery_from_list(&items) {
                    pass1.push(ContentBlock::ImageGallery {
                        items: gallery_items,
                    });
                } else {
                    let recurse_items = items
                        .into_iter()
                        .map(|item| ListItem {
                            blocks: if may_have_gallery_candidates(&item.blocks) {
                                coalesce_image_galleries(item.blocks)
                            } else {
                                item.blocks
                            },
                            checked: item.checked,
                        })
                        .collect();
                    pass1.push(ContentBlock::List {
                        ordered,
                        start,
                        items: recurse_items,
                    });
                }
            }
            ContentBlock::Blockquote(inner) => {
                let processed = if may_have_gallery_candidates(&inner) {
                    coalesce_image_galleries(inner)
                } else {
                    inner
                };
                pass1.push(ContentBlock::Blockquote(processed));
            }
            other => pass1.push(other),
        }
    }

    coalesce_top_level_image_runs(pass1)
}

fn coalesce_top_level_image_runs(blocks: Vec<ContentBlock>) -> Vec<ContentBlock> {
    let has_top_level_image = blocks.iter().any(|b| {
        matches!(
            b,
            ContentBlock::Image { .. } | ContentBlock::ImageGallery { .. }
        )
    });
    if !has_top_level_image {
        return blocks;
    }

    let mut out: Vec<ContentBlock> = Vec::with_capacity(blocks.len());
    let mut i = 0;

    while i < blocks.len() {
        if let Some((first_items, next_idx)) = try_consume_image_entry(&blocks, i) {
            let mut gallery_items = first_items;
            let mut cursor = next_idx;

            while cursor < blocks.len() {
                if let Some((mut more_items, adv_idx)) = try_consume_image_entry(&blocks, cursor) {
                    gallery_items.append(&mut more_items);
                    cursor = adv_idx;
                } else {
                    break;
                }
            }

            if gallery_items.len() >= 2 {
                out.push(ContentBlock::ImageGallery {
                    items: gallery_items,
                });
                i = cursor;
                continue;
            } else if gallery_items.len() == 1 {
                let item = gallery_items.into_iter().next().expect("single item");
                if item.caption.is_some() {
                    out.push(ContentBlock::ImageGallery { items: vec![item] });
                } else {
                    out.push(ContentBlock::Image {
                        url: item.url,
                        title: item.title,
                        alt: item.alt,
                    });
                }
                i = cursor;
                continue;
            }
        }

        out.push(blocks[i].clone());
        i += 1;
    }

    out
}

fn try_consume_image_entry(
    blocks: &[ContentBlock],
    idx: usize,
) -> Option<(Vec<GalleryItem>, usize)> {
    match blocks.get(idx)? {
        ContentBlock::ImageGallery { items } => Some((items.clone(), idx + 1)),
        ContentBlock::Image { url, title, alt } => {
            let mut next = idx + 1;
            let mut caption = None;
            if let Some(ContentBlock::Paragraph(p)) = blocks.get(next)
                && is_short_image_label(p)
                && (caption_matches_image(p, url, alt)
                    || !matches!(blocks.get(next + 1), Some(ContentBlock::Image { .. })))
            {
                caption = Some(p.clone());
                next += 1;
            }
            Some((
                vec![GalleryItem {
                    url: url.clone(),
                    title: title.clone(),
                    alt: alt.clone(),
                    caption,
                }],
                next,
            ))
        }
        ContentBlock::Heading { level, markup } => {
            if !is_short_image_label(markup) {
                return None;
            }
            match blocks.get(idx + 1)? {
                ContentBlock::ImageGallery { items } if items.len() == 1 => {
                    let mut cloned = items.clone();
                    if cloned[0].caption.is_none() {
                        cloned[0].caption = Some(markup.clone());
                    }
                    Some((cloned, idx + 2))
                }
                ContentBlock::Image { url, title, alt } => {
                    let mut next = idx + 2;
                    let mut trailing_caption = None;
                    if let Some(ContentBlock::Paragraph(p)) = blocks.get(next)
                        && is_short_image_label(p)
                        && caption_matches_image(p, url, alt)
                    {
                        trailing_caption = Some(p.clone());
                        next += 1;
                    }

                    let another_image_follows = is_followed_by_image_entry(blocks, next);
                    if *level >= 2
                        || caption_matches_image(markup, url, alt)
                        || another_image_follows
                    {
                        let chosen_caption = trailing_caption.or_else(|| Some(markup.clone()));
                        Some((
                            vec![GalleryItem {
                                url: url.clone(),
                                title: title.clone(),
                                alt: alt.clone(),
                                caption: chosen_caption,
                            }],
                            next,
                        ))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
        ContentBlock::Paragraph(markup) => {
            if !is_short_image_label(markup) {
                return None;
            }
            match blocks.get(idx + 1)? {
                ContentBlock::ImageGallery { items } if items.len() == 1 => {
                    let mut cloned = items.clone();
                    if cloned[0].caption.is_none() {
                        cloned[0].caption = Some(markup.clone());
                    }
                    Some((cloned, idx + 2))
                }
                ContentBlock::Image { url, title, alt } => {
                    let mut next = idx + 2;
                    let mut trailing_caption = None;
                    if let Some(ContentBlock::Paragraph(p)) = blocks.get(next)
                        && is_short_image_label(p)
                        && caption_matches_image(p, url, alt)
                    {
                        trailing_caption = Some(p.clone());
                        next += 1;
                    }
                    let labeled_pair_follows = is_followed_by_labeled_image_entry(blocks, next)
                        && !markup.trim_end().ends_with('.');

                    if caption_matches_image(markup, url, alt) || labeled_pair_follows {
                        let chosen_caption = trailing_caption.or_else(|| Some(markup.clone()));
                        Some((
                            vec![GalleryItem {
                                url: url.clone(),
                                title: title.clone(),
                                alt: alt.clone(),
                                caption: chosen_caption,
                            }],
                            next,
                        ))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_followed_by_image_entry(blocks: &[ContentBlock], next: usize) -> bool {
    matches!(
        blocks.get(next),
        Some(ContentBlock::Image { .. } | ContentBlock::ImageGallery { .. })
    ) || is_followed_by_labeled_image_entry(blocks, next)
}

fn is_followed_by_labeled_image_entry(blocks: &[ContentBlock], next: usize) -> bool {
    matches!(
        blocks.get(next),
        Some(ContentBlock::Heading { .. } | ContentBlock::Paragraph(_))
    ) && matches!(
        blocks.get(next + 1),
        Some(ContentBlock::Image { .. } | ContentBlock::ImageGallery { .. })
    )
}

fn is_short_image_label(markup: &str) -> bool {
    let trimmed = markup.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 160
        && !trimmed.ends_with(':')
        && !trimmed.contains('\n')
}

fn caption_matches_image(label_markup: &str, url: &str, alt: &str) -> bool {
    let stripped = strip_pango_markup(label_markup, false);
    let clean_label = stripped.trim().to_lowercase();
    if clean_label.is_empty() {
        return false;
    }
    let url_lower = url.to_lowercase();
    if url_lower.ends_with(&clean_label) || url_lower.contains(&format!("/{clean_label}.")) {
        return true;
    }
    let alt_lower = alt.trim().to_lowercase();
    !alt_lower.is_empty() && (clean_label == alt_lower || alt_lower.starts_with(&clean_label))
}

fn try_extract_gallery_from_list(items: &[ListItem]) -> Option<Vec<GalleryItem>> {
    if items.is_empty() {
        return None;
    }

    let mut gallery = Vec::with_capacity(items.len());

    for item in items {
        if item.checked.is_some() || item.blocks.is_empty() || item.blocks.len() > 3 {
            return None;
        }

        let mut found_img: Option<(String, String, String)> = None;
        let mut caption_parts: Vec<String> = Vec::new();

        for b in &item.blocks {
            match b {
                ContentBlock::Image { url, title, alt } => {
                    if found_img.is_some() {
                        return None;
                    }
                    found_img = Some((url.clone(), title.clone(), alt.clone()));
                }
                ContentBlock::Paragraph(markup) | ContentBlock::Heading { markup, .. } => {
                    if markup.len() > 240 {
                        return None;
                    }
                    if found_img.is_none()
                        && let Some((media_url, label_opt)) =
                            try_extract_media_path_from_markup(markup)
                    {
                        found_img = Some((media_url, String::new(), String::new()));
                        if let Some(lbl) = label_opt {
                            caption_parts.push(lbl);
                        }
                        continue;
                    }
                    let t = markup.trim().to_string();
                    if !t.is_empty() && !caption_parts.contains(&t) {
                        caption_parts.push(t);
                    }
                }
                _ => return None,
            }
        }

        let (url, title, alt) = found_img?;
        let caption = caption_parts.last().cloned();

        gallery.push(GalleryItem {
            url,
            title,
            alt,
            caption,
        });
    }

    Some(gallery)
}

fn has_media_extension(path_or_url: &str) -> bool {
    let trimmed = path_or_url.trim();
    const MEDIA_EXTS: &[&str] = &[
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".svg", ".mp4", ".webm", ".mkv", ".mov",
        ".avi", ".mp3", ".flac", ".wav", ".ogg", ".m4a", ".opus", ".aac",
    ];
    MEDIA_EXTS.iter().any(|ext| {
        trimmed.len() >= ext.len() && trimmed[trimmed.len() - ext.len()..].eq_ignore_ascii_case(ext)
    })
}

fn try_extract_media_path_from_markup(markup: &str) -> Option<(String, Option<String>)> {
    let trimmed = markup.trim();
    if let Some(rest) = trimmed.strip_prefix("<a href=\"")
        && let Some(end_quote) = rest.find("\">")
        && let Some(inner) = rest[end_quote + 2..].strip_suffix("</a>")
    {
        let href = strip_pango_markup(&rest[..end_quote], false);
        if (href.starts_with('/') || href.starts_with("file://")) && has_media_extension(&href) {
            return Some((href, Some(inner.to_string())));
        }
    }

    let clean = trimmed
        .strip_prefix("<tt>")
        .and_then(|s| s.strip_suffix("</tt>"))
        .unwrap_or(trimmed)
        .trim();
    if (clean.starts_with('/') || clean.starts_with("file://"))
        && !clean.contains('\n')
        && has_media_extension(clean)
    {
        return Some((clean.to_string(), None));
    }
    None
}
