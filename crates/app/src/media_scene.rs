//! Pictures in the conversation, for snapshots and tests.

use std::rc::Rc;

use boxxy_assets::image::ThumbnailSpec;
use boxxy_claw_protocol::PersistentClawRow;
use boxxy_viewer::media::{ATTACHMENT_SPEC, CARD_SPEC, FULL_SPEC, GALLERY_SPEC, insert_media};
use boxxy_viewer::{CachedThumbnail, GalleryItem, LinkSafetyPolicy};
use rune::Pixels;

use crate::{AppScene, BootstrapState};

const MARKDOWN: &str = "Here are the **renders**:\n\n\
![Sea](/demo/sea.png \"Sea\")\n\n![Dusk](/demo/dusk.png)\n\n![Clip](/demo/clip.mp4)\n\n\
A wide one:\n\n![Wide](/demo/wide.png)\n\n\
| Theme | Preview |\n|---|---|\n| Dusk | ![Dusk](/demo/dusk.png) |\n";

/// Names, colors and sizes of the pictures.
const PICTURES: [(&str, [u8; 3], [u32; 2]); 3] = [
    ("/demo/sea.png", [40, 120, 200], [640, 400]),
    ("/demo/dusk.png", [200, 90, 70], [400, 400]),
    ("/demo/wide.png", [90, 170, 90], [800, 200]),
];

fn gradient([r, g, b]: [u8; 3], [w, h]: [u32; 2]) -> CachedThumbnail {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let light = |c: u8| (u32::from(c) * (h + x * h / w + y) / (3 * h)).min(255) as u8;
            rgba.extend([light(r), light(g), light(b), 255]);
        }
    }
    CachedThumbnail {
        pixels: Pixels::from_shared(w, h, rgba.into()),
        width: w,
        height: h,
        original_width: w,
        original_height: h,
    }
}

fn load_pictures() {
    for (url, color, size) in PICTURES {
        let picture = gradient(color, size);
        for spec in [CARD_SPEC, GALLERY_SPEC, ATTACHMENT_SPEC, FULL_SPEC] {
            let spec: ThumbnailSpec = spec;
            insert_media(url, spec, picture.clone());
        }
    }
}

pub(crate) fn show_media(s: &mut BootstrapState) {
    load_pictures();
    s.scene = AppScene::Live;
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    pane.open_claw_with_extracted_text(None);
    let timeline = Rc::make_mut(&mut pane.claw_mut().timeline);
    timeline.push_row(PersistentClawRow::User {
        pane_id: "p".into(),
        content: "Compare these".into(),
        images: vec!["/demo/sea.png".into(), "/demo/dusk.png".into()],
        text_attachments: vec!["notes.txt".into()],
    });
    timeline.push_row(PersistentClawRow::Diagnosis {
        pane_id: "p".into(),
        agent_name: Some("Niko Una".into()),
        character_id: Some("niko-una".into()),
        content: MARKDOWN.into(),
        trace: Vec::new(),
        usage: None,
    });
}

fn pictures() -> Vec<GalleryItem> {
    let item = |(url, ..): &(&str, _, _)| GalleryItem {
        url: (*url).to_string(),
        title: String::new(),
        alt: String::new(),
        caption: None,
    };
    PICTURES.iter().map(item).collect()
}

pub(crate) fn show_lightbox(s: &mut BootstrapState) {
    show_media(s);
    s.live_media
        .open_images(pictures(), 1, LinkSafetyPolicy::LocalAndWeb);
}

pub(crate) fn show_media_menu(s: &mut BootstrapState) {
    show_media(s);
    s.live_media.open_menu(
        pictures().remove(0),
        [300, 200],
        LinkSafetyPolicy::LocalAndWeb,
    );
}
