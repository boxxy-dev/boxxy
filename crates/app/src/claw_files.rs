//! Gets files into the composer: the system file picker, and reading on a worker thread.

use std::path::PathBuf;

use boxxy_claw_widget::{
    ClawInputHost, ComposerEvent, IngestBatch, IngestRequest, IngestSource, TEXT_EXTENSIONS,
};
use rune::{FileDialogOptions, Tx};

use crate::BootstrapState;
use crate::live::LiveSession;
use crate::live_claw::ClawUpdate;

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
/// Text files that no listed extension covers.
const TEXT_TYPES: &[&str] = &["text/*", "application/json", "application/xml"];

impl LiveSession {
    pub(crate) fn pick_files(&self, pane_id: &str, tx: &mut Tx) {
        let supported = [IMAGE_EXTENSIONS, TEXT_EXTENSIONS, TEXT_TYPES].concat();
        let cwd = {
            let win = self.window.borrow();
            win.pane(pane_id).and_then(|p| p.working_dir.clone())
        };
        let options = FileDialogOptions {
            title: "Add Photos & Files".into(),
            directory: cwd.filter(|c| !c.trim().is_empty()).map(PathBuf::from),
            ..Default::default()
        }
        .filter(
            "Photos, Text & Code (PNG, JPEG, WebP, GIF, Text)",
            &supported,
        )
        .filter("Images (PNG, JPEG, WebP, GIF)", IMAGE_EXTENSIONS)
        .filter("All Files", &["*"]);
        let pane_id = pane_id.to_string();
        tx.open_files(options, move |s: &mut BootstrapState, answer, _tx| {
            let live = s.live.clone();
            let request = {
                let mut win = live.window.borrow_mut();
                let Some(pane) = win.pane_mut(&pane_id) else {
                    return;
                };
                let msgbar = &mut pane.aux_mut().claw_overlay.msgbar;
                msgbar.picker_open = false;
                match answer {
                    Ok(Some(paths)) if !paths.is_empty() => {
                        Ok(msgbar.begin_ingest(IngestSource::Picker, paths, None))
                    }
                    Ok(_) => return,
                    Err(err) => Err(err.to_string()),
                }
            };
            match request {
                Ok(request) => live.read_files(&pane_id, request),
                Err(err) => live.notify("Could not open the file picker".into(), Some(err)),
            }
        });
    }

    pub(crate) fn read_files(&self, pane_id: &str, request: IngestRequest) {
        let updates = self.updates();
        let pane_id = pane_id.to_string();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let batch = request.run();
            updates.claw(ClawUpdate::FilesRead { pane_id, batch });
        });
    }

    /// Attaches files that were read, then sends the message if it was waiting for them.
    pub(crate) fn attach_read_files(
        &self,
        inputs: &mut ClawInputHost,
        pane_id: &str,
        batch: IngestBatch,
        tx: &mut Tx,
    ) {
        let (notices, ready) = {
            let mut win = self.window.borrow_mut();
            let (Some(pane), Some(input)) = (win.pane_mut(pane_id), inputs.get_mut(pane_id)) else {
                return;
            };
            let msgbar = &mut pane.aux_mut().claw_overlay.msgbar;
            let edit = &mut input.composer;
            let notices = msgbar.finish_ingest(edit, batch);
            (notices, msgbar.take_ready(edit))
        };
        for notice in notices {
            self.notify(notice, None);
        }
        if ready {
            self.handle_composer_event(inputs, pane_id, ComposerEvent::Submit, tx);
        }
    }
}
