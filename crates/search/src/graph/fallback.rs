//! Uses the primary provider while it has a graph, and the fallback otherwise, and says so in the status.

use super::provider::{CodeGraphProvider, ProviderName, Status};
use super::{ImportantFile, Neighbor, Symbol};

pub struct FallbackProvider {
    primary: Box<dyn CodeGraphProvider>,
    fallback: Box<dyn CodeGraphProvider>,
    primary_required: bool,
    using_fallback: bool,
    missing: bool,
    reason: String,
}

impl FallbackProvider {
    pub fn new(
        primary: Box<dyn CodeGraphProvider>,
        fallback: Box<dyn CodeGraphProvider>,
        primary_required: bool,
    ) -> Self {
        Self {
            primary,
            fallback,
            primary_required,
            using_fallback: false,
            missing: false,
            reason: String::new(),
        }
    }

    /// Chooses the provider for the next query. The reason is kept so the status can explain a fallback.
    fn select(&mut self) -> &mut dyn CodeGraphProvider {
        let status = self.primary.status();
        if status.available {
            self.using_fallback = false;
            return self.primary.as_mut();
        }
        self.reason = status.message;
        self.missing = status.not_installed == Some(true);
        self.using_fallback = true;
        self.fallback.as_mut()
    }
}

impl CodeGraphProvider for FallbackProvider {
    fn name(&self) -> ProviderName {
        if self.using_fallback { self.fallback.name() } else { self.primary.name() }
    }

    fn status(&mut self) -> Status {
        let active = self.select();
        let status = active.status();
        if !self.using_fallback || (!self.primary_required && self.missing) {
            return status;
        }
        Status {
            degraded: true,
            message: format!(
                "{} Using {} graph instead. {}",
                self.reason,
                self.fallback.name().as_str(),
                status.message
            ),
            ..status
        }
    }

    fn refresh(&mut self) -> Status {
        self.primary.refresh();
        self.fallback.refresh();
        self.status()
    }

    fn find_symbols(&mut self, text: &str, limit: usize) -> Vec<Symbol> {
        self.select().find_symbols(text, limit)
    }

    fn neighbors(&mut self, path: &str, depth: usize, limit: usize) -> Vec<Neighbor> {
        self.select().neighbors(path, depth, limit)
    }

    fn path(&mut self, from: &str, to: &str) -> Option<Vec<String>> {
        self.select().path(from, to)
    }

    fn important_files(&mut self, limit: usize) -> Vec<ImportantFile> {
        self.select().important_files(limit)
    }
}
