//! Side questions (`/btw`): asked next to the conversation, without interrupting or saving to it.

mod ask;
mod state;
#[cfg(test)]
mod tests;
mod view;

pub use ask::AskField;
pub use state::{
    BtwAction, BtwAgent, BtwEffect, BtwExchange, BtwPage, BtwRequest, BtwState, BtwStatus,
    PriorExchange,
};
pub use view::{ask_completions_key, ask_field_key, btw_button_view, btw_dialog_view};
