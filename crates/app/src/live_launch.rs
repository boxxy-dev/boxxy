//! Launches of Boxxy that another process handed over, because this one was already running.

#![forbid(unsafe_code)]

use boxxy_cli::{LaunchRequest, LaunchTarget};
use boxxy_settings::Settings;

use crate::live::LiveSession;
use crate::single_instance::ActivationPayload;
use crate::windows;

/// What the shell of a new tab starts with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShellLaunch {
    pub(crate) cwd: Option<String>,
    pub(crate) command: Option<Vec<String>>,
    pub(crate) title: Option<String>,
}

impl From<LaunchRequest> for ShellLaunch {
    fn from(request: LaunchRequest) -> Self {
        Self {
            cwd: request
                .working_dir
                .map(|dir| dir.to_string_lossy().into_owned()),
            command: request.command,
            title: request.title,
        }
    }
}

impl LiveSession {
    /// The folder of the active pane, if new shells are to start there.
    pub(crate) fn inherited_cwd(&self) -> Option<String> {
        if !Settings::load().preserve_working_dir {
            return None;
        }
        let win = self.window.borrow();
        let tab = win.active_tab()?;
        let pane = tab.terminal.active_pane();
        pane.and_then(|p| p.working_dir.clone())
            .or_else(|| tab.cwd.clone())
    }

    /// Does what the launch asked for, and brings its window to the front.
    pub(crate) fn launch(&self, payload: ActivationPayload) {
        let ActivationPayload {
            request,
            activation_token: token,
        } = payload;
        let target = request.target;
        let mut shell = ShellLaunch::from(request);
        match target {
            LaunchTarget::Present => {}
            LaunchTarget::NewTab => self.open_tab(shell),
            LaunchTarget::Default | LaunchTarget::NewWindow => {
                if shell == ShellLaunch::default() {
                    shell.cwd = self.inherited_cwd();
                }
                let window_id = self.open_new_window(shell);
                windows::raise(&window_id, token);
                return;
            }
        }
        let window_id = self.window.borrow().window_id.clone();
        windows::raise(&window_id, token);
    }
}
