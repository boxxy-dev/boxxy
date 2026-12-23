//! Character Spotlight, a small window over the desktop to talk to a character. It runs as its own
//! process (`boxxy-terminal +spotlight`), which stays hidden between uses.

#![forbid(unsafe_code)]

mod agent;
#[doc(hidden)]
pub mod demo;
mod history;
mod service;
mod session;
mod state;
mod surface;
mod view;

#[cfg(test)]
mod tests;

use std::process::ExitCode;

pub use agent::StartAgent;
pub use service::{SpotlightAction, SpotlightRequest};

/// Hands `request` to the Spotlight that already runs, or becomes it.
#[must_use]
pub fn run(request: SpotlightRequest, start_agent: StartAgent) -> ExitCode {
    let runtime = boxxy_sys_utils::runtime();
    // Holds the name for as long as the app runs.
    let conn = match runtime.block_on(service::claim_or_forward(&request)) {
        Ok(Some(conn)) => conn,
        Ok(None) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Could not open Spotlight: {err}");
            return ExitCode::FAILURE;
        }
    };
    rune::prewarm_gpu();
    rune::text::prewarm_system_fonts();
    rune::set_app_id(boxxy_sys_utils::spotlight_app_id());

    boxxy_settings::Settings::init();
    boxxy_viewer::media::set_media_notifier(|| surface::send(agent::Event::Redraw));
    let app = surface::build();
    agent::connect(conn.clone(), start_agent);
    surface::apply(request);
    app.run();
    ExitCode::SUCCESS
}
