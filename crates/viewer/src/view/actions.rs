//! What controls in a viewer ask for, and what their owner must then do.

use super::BlockId;
use crate::parser::blocks::{GalleryItem, LinkSafetyPolicy};

/// User interaction emitted by a `StructuredViewer`. Switches carry the state they switch to, so
/// that a control drawn before a change cannot undo it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerAction {
    OpenLink(String),
    /// Copy `text`. The block's button shows a tick.
    Copy(BlockId, String),
    SetCodeCollapsed(BlockId, bool),
    SetDiffExpanded(BlockId, bool),
    SetDiffCompact(BlockId, bool),
    SetDiffOriginal(BlockId, bool),
    /// Open the picture at `index` in the lightbox, with the others beside it.
    OpenImages {
        items: Vec<GalleryItem>,
        index: usize,
    },
    /// Open the file or page in its own application.
    OpenMedia(String),
    /// Show what can be done with `item`, at a point of the window.
    OpenMediaMenu {
        item: GalleryItem,
        at: [i32; 2],
    },
}

/// Work for whoever owns the viewer. Links and pictures have passed its safety policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerEffect {
    Copy(String),
    OpenLink(String),
    OpenImages {
        items: Vec<GalleryItem>,
        index: usize,
        policy: LinkSafetyPolicy,
    },
    OpenMedia(String),
    OpenMediaMenu {
        item: GalleryItem,
        at: [i32; 2],
        policy: LinkSafetyPolicy,
    },
}
