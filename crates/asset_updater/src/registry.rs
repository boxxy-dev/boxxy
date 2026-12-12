//! Factory registry holding all active [`AssetUpdateProvider`] implementations.

use crate::provider::AssetUpdateProvider;
use std::collections::HashMap;
use std::sync::Arc;

/// Builder for [`AssetUpdateRegistry`].
#[derive(Default)]
pub struct AssetUpdateRegistryBuilder {
    providers: Vec<Arc<dyn AssetUpdateProvider>>,
    by_id: HashMap<&'static str, usize>,
}

impl AssetUpdateRegistryBuilder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a provider, replacing any existing entry with the same `id()`.
    #[must_use]
    pub fn register<P: AssetUpdateProvider + 'static>(mut self, provider: P) -> Self {
        self.register_arc(Arc::new(provider));
        self
    }

    pub fn register_arc(&mut self, provider: Arc<dyn AssetUpdateProvider>) -> &mut Self {
        let id = provider.id();
        if let Some(&idx) = self.by_id.get(id) {
            log::warn!("Replacing duplicate AssetUpdateProvider registration for '{id}'");
            self.providers[idx] = provider;
        } else {
            let idx = self.providers.len();
            self.providers.push(provider);
            self.by_id.insert(id, idx);
        }
        self
    }

    #[must_use]
    pub fn build(self) -> AssetUpdateRegistry {
        AssetUpdateRegistry {
            providers: self.providers,
            by_id: self.by_id,
        }
    }
}

/// Immutable registry of [`AssetUpdateProvider`] instances.
#[derive(Default, Clone)]
pub struct AssetUpdateRegistry {
    providers: Vec<Arc<dyn AssetUpdateProvider>>,
    by_id: HashMap<&'static str, usize>,
}

impl AssetUpdateRegistry {
    #[must_use]
    pub fn builder() -> AssetUpdateRegistryBuilder {
        AssetUpdateRegistryBuilder::new()
    }

    #[must_use]
    pub fn providers(&self) -> &[Arc<dyn AssetUpdateProvider>] {
        &self.providers
    }

    #[must_use]
    pub fn get(&self, provider_id: &str) -> Option<&Arc<dyn AssetUpdateProvider>> {
        self.by_id
            .get(provider_id)
            .and_then(|&idx| self.providers.get(idx))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}
