//! Binding between the pane's `TextEdit` (owned by app state, outside the window `RefCell`)
//! and the `MsgBar` that renders and edits it.

use super::attachment::{AttachmentManager, AttachmentPayload};
use boxxy_core_widgets::EditField;
use rune::{ClipboardContent, KeyEvent, TextEdit, Tx};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// Something the user did in the composer that needs both the text and the pane's `MsgBarState`.
#[derive(Debug)]
pub enum ComposerEvent<'a> {
    /// The text changed.
    Edited,
    CaretMoved,
    /// Key preview, before Rune edits the field.
    Key(&'a KeyEvent),
    Paste(&'a ClipboardContent),
    /// Files from another app are over the drawer, or have left it.
    DropHover(bool),
    Drop(&'a [PathBuf]),
    /// The pointer is over this byte of the text.
    Hover(Option<usize>),
    AcceptCompletion(usize),
    Submit,
    /// The text field of the waiting proposal changed.
    ProposalEdited,
    /// Something in the field for a side question.
    Ask(AskEvent<'a>),
}

/// [`ComposerEvent`]s of the side question's field.
#[derive(Debug)]
pub enum AskEvent<'a> {
    Edited,
    CaretMoved,
    /// Key preview, before Rune edits the field.
    Key(&'a KeyEvent),
    AcceptCompletion(usize),
    Submit,
}

/// Edits requested by code that can only reach `MsgBarState`; applied by [`ClawInputHost::sync`].
#[derive(Debug, Clone)]
pub enum ComposerOp {
    Focus,
    Blur,
    Paste(String),
    Restore(Box<ComposerDraft>),
}

/// Text plus the attachments its pills refer to.
#[derive(Debug, Clone)]
pub struct ComposerDraft {
    pub edit: TextEdit,
    pub attachments: AttachmentManager,
}

/// A sent message, with the draft kept so a failed send can put it back.
#[derive(Debug, Clone)]
pub struct ComposerSubmission {
    pub payload: AttachmentPayload,
    pub draft: ComposerDraft,
}

/// Text fields of one pane's Claw drawer.
#[derive(Debug, Clone)]
pub struct ClawInput {
    pub composer: TextEdit,
    /// A proposed command, or the values for a script's template.
    pub proposal: TextEdit,
    /// A side question that has not been asked yet.
    pub ask: TextEdit,
}

impl ClawInput {
    /// Whether a field of the drawer has focus. The side question is not in the drawer.
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.composer.focused || self.proposal.focused
    }
}

impl Default for ClawInput {
    fn default() -> Self {
        Self {
            composer: TextEdit::new(""),
            proposal: TextEdit::new(""),
            ask: TextEdit::new(""),
        }
    }
}

/// Claw text fields for every pane in the window, keyed by pane id, and the sidebar's.
#[derive(Debug, Clone)]
pub struct ClawInputHost {
    panes: HashMap<String, ClawInput>,
    /// The new name of a past conversation or a bookmark. Only one menu is open at a time.
    pub rename: TextEdit,
    /// The search in the sidebar's bookmarks.
    pub bookmark_search: TextEdit,
    /// The search in the sidebar's conversations.
    pub history_search: TextEdit,
    /// The search of the Store's tab on show.
    pub store_search: TextEdit,
    /// The search in the Tabs Overview.
    pub tab_search: TextEdit,
    /// The two ends of the commit range in What's New.
    pub commit_range: [TextEdit; 2],
}

impl Default for ClawInputHost {
    fn default() -> Self {
        Self {
            panes: HashMap::new(),
            rename: TextEdit::new(""),
            bookmark_search: TextEdit::new(""),
            history_search: TextEdit::new(""),
            store_search: TextEdit::new(""),
            tab_search: TextEdit::new(""),
            commit_range: [TextEdit::new(""), TextEdit::new("")],
        }
    }
}

impl ClawInputHost {
    #[must_use]
    pub fn get(&self, pane_id: &str) -> Option<&ClawInput> {
        self.panes.get(pane_id)
    }

    pub fn get_mut(&mut self, pane_id: &str) -> Option<&mut ClawInput> {
        self.panes.get_mut(pane_id)
    }

    pub fn ensure(&mut self, pane_id: &str) -> &mut ClawInput {
        if !self.panes.contains_key(pane_id) {
            self.panes.insert(pane_id.to_string(), ClawInput::default());
        }
        self.panes.get_mut(pane_id).expect("inserted above")
    }

    /// Drops the fields of panes that no longer exist.
    pub fn insert(&mut self, pane_id: String, input: ClawInput) {
        self.panes.insert(pane_id, input);
    }

    /// Takes out the fields of the panes that are not open.
    pub fn take_closed(&mut self, is_open: impl Fn(&str) -> bool) -> Vec<(String, ClawInput)> {
        self.panes.extract_if(|id, _| !is_open(id)).collect()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.panes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }
}

type HostAccess<S> = Rc<dyn for<'s> Fn(&'s mut S) -> &'s mut ClawInputHost>;
type HostEvent<S> = Rc<dyn Fn(&mut S, &str, ComposerEvent<'_>, &mut Tx) -> bool>;

/// Window-wide access to [`ClawInputHost`], threaded through the split tree to each pane.
pub struct ClawInputBinding<'a, S> {
    host: &'a ClawInputHost,
    access: HostAccess<S>,
    on_event: HostEvent<S>,
}

impl<'a, S: 'static> ClawInputBinding<'a, S> {
    pub fn new(
        host: &'a ClawInputHost,
        access: impl for<'s> Fn(&'s mut S) -> &'s mut ClawInputHost + 'static,
        on_event: impl Fn(&mut S, &str, ComposerEvent<'_>, &mut Tx) -> bool + 'static,
    ) -> Self {
        Self {
            host,
            access: Rc::new(access),
            on_event: Rc::new(on_event),
        }
    }

    #[must_use]
    pub fn rename_field(&self) -> EditField<'a, S> {
        let access = self.access.clone();
        EditField::new(
            &self.host.rename,
            rune::edit_access(move |s: &mut S| &mut access(s).rename),
        )
    }

    #[must_use]
    pub fn bookmark_search_field(&self) -> EditField<'a, S> {
        let access = self.access.clone();
        EditField::new(
            &self.host.bookmark_search,
            rune::edit_access(move |s: &mut S| &mut access(s).bookmark_search),
        )
    }

    #[must_use]
    pub fn history_search_field(&self) -> EditField<'a, S> {
        let access = self.access.clone();
        EditField::new(
            &self.host.history_search,
            rune::edit_access(move |s: &mut S| &mut access(s).history_search),
        )
    }

    #[must_use]
    pub fn store_search_field(&self) -> EditField<'a, S> {
        let access = self.access.clone();
        EditField::new(
            &self.host.store_search,
            rune::edit_access(move |s: &mut S| &mut access(s).store_search),
        )
    }

    #[must_use]
    pub fn tab_search_field(&self) -> EditField<'a, S> {
        let access = self.access.clone();
        EditField::new(
            &self.host.tab_search,
            rune::edit_access(move |s: &mut S| &mut access(s).tab_search),
        )
    }

    #[must_use]
    pub fn commit_range_fields(&self) -> [EditField<'a, S>; 2] {
        [0, 1].map(|end| {
            let access = self.access.clone();
            EditField::new(
                &self.host.commit_range[end],
                rune::edit_access(move |s: &mut S| &mut access(s).commit_range[end]),
            )
        })
    }

    /// The composer binding for `pane_id`, or `None` until its fields exist.
    #[must_use]
    pub fn for_pane(&self, pane_id: &str) -> Option<ComposerBinding<'a, S>> {
        let input = self.host.get(pane_id)?;
        Some(ComposerBinding {
            edit: &input.composer,
            proposal: &input.proposal,
            ask: &input.ask,
            pane_id: Rc::from(pane_id),
            access: self.access.clone(),
            on_event: self.on_event.clone(),
        })
    }
}

/// One pane's composer: the text to draw and how handlers reach it again.
pub struct ComposerBinding<'a, S> {
    pub(super) edit: &'a TextEdit,
    pub(crate) proposal: &'a TextEdit,
    pub(crate) ask: &'a TextEdit,
    pane_id: Rc<str>,
    access: HostAccess<S>,
    on_event: HostEvent<S>,
}

impl<S: 'static> ComposerBinding<'_, S> {
    pub(crate) fn pane_id(&self) -> &str {
        &self.pane_id
    }

    /// Lens for `El::on_edit_opt`; `None` once the pane has closed.
    pub(super) fn lens(&self) -> impl for<'s> Fn(&'s mut S) -> Option<&'s mut TextEdit> + 'static {
        let (access, pane_id) = (self.access.clone(), self.pane_id.clone());
        rune::edit_access_opt(move |s: &mut S| {
            access(s).get_mut(&pane_id).map(|input| &mut input.composer)
        })
    }

    /// [`Self::lens`] for the proposal's field.
    pub(crate) fn proposal_lens(
        &self,
    ) -> impl for<'s> Fn(&'s mut S) -> Option<&'s mut TextEdit> + 'static {
        let (access, pane_id) = (self.access.clone(), self.pane_id.clone());
        rune::edit_access_opt(move |s: &mut S| {
            access(s).get_mut(&pane_id).map(|input| &mut input.proposal)
        })
    }

    /// [`Self::lens`] for the side question's field.
    pub(crate) fn ask_lens(
        &self,
    ) -> impl for<'s> Fn(&'s mut S) -> Option<&'s mut TextEdit> + 'static {
        let (access, pane_id) = (self.access.clone(), self.pane_id.clone());
        rune::edit_access_opt(move |s: &mut S| {
            access(s).get_mut(&pane_id).map(|input| &mut input.ask)
        })
    }

    pub(crate) fn sender(
        &self,
    ) -> impl Fn(&mut S, ComposerEvent<'_>, &mut Tx) -> bool + Clone + 'static {
        let (on_event, pane_id) = (self.on_event.clone(), self.pane_id.clone());
        move |s, event, tx| on_event(s, &pane_id, event, tx)
    }
}
