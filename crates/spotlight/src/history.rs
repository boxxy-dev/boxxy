//! Earlier prompts, which Up and Down bring back.

const MAX: usize = 100;

#[derive(Default)]
pub(crate) struct History {
    prompts: Vec<String>,
    at: Option<usize>,
    draft: String,
}

impl History {
    /// Takes the agent's list and keeps what was typed here since.
    pub(crate) fn merge(&mut self, saved: Vec<String>) {
        let own = std::mem::take(&mut self.prompts);
        for prompt in saved {
            self.add(&prompt);
        }
        for prompt in own {
            if !self.prompts.contains(&prompt) {
                self.add(&prompt);
            }
        }
        self.at = None;
    }

    pub(crate) fn add(&mut self, prompt: &str) {
        let prompt = prompt.trim();
        if !prompt.is_empty() && self.prompts.last().is_none_or(|last| last != prompt) {
            self.prompts.push(prompt.to_string());
            if self.prompts.len() > MAX {
                self.prompts.remove(0);
            }
        }
        self.reset();
    }

    pub(crate) fn reset(&mut self) {
        self.at = None;
        self.draft.clear();
    }

    pub(crate) fn older(&mut self, current: &str) -> Option<String> {
        let at = match self.at {
            Some(at) => at.saturating_sub(1),
            None => {
                let last = self.prompts.len().checked_sub(1)?;
                self.draft = current.to_string();
                last
            }
        };
        self.at = Some(at);
        self.prompts.get(at).cloned()
    }

    /// Ends with the text that was there before.
    pub(crate) fn newer(&mut self) -> Option<String> {
        let at = self.at? + 1;
        if let Some(prompt) = self.prompts.get(at) {
            self.at = Some(at);
            return Some(prompt.clone());
        }
        self.at = None;
        Some(std::mem::take(&mut self.draft))
    }
}
