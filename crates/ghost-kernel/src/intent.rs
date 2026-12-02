//! Intents (docs/architecture-plan.md §3): typed requests between modules that don't know each
//! other. A module emits a value ([`crate::Shell::emit`]); the handlers registered for its type
//! ([`crate::Builder::on_intent`]) are offered it in registration order until one takes it, then
//! the type's fallback ([`crate::Builder::intent_fallback`], at most one, usually the shell's).
//! `emit` returns whether anyone took it, so the caller can fall back itself when nobody did.
//!
//! An intent is any `'static` type, declared in a Tier-3 crate both sides depend on (`media-core`,
//! `browser-signin`, later `stream-core`), never in a module. Those crates need no kernel
//! dependency for it, so headless ones stay rune-free (scripts/arch-check.ts rule 3).

use std::any::{Any, TypeId};
use std::collections::HashMap;

use crate::Shell;

/// Offered an intent: true when it took it (no later handler sees it).
pub type IntentFn<I> = fn(&mut Shell, &I, &mut rune::Tx) -> bool;

/// Every intent type's handlers and fallback, type-erased (each entry is an `IntentFn<I>` for its
/// key's `I`).
#[derive(Default)]
pub(crate) struct Intents {
    handlers: HashMap<TypeId, Vec<Box<dyn Any + Send + Sync>>>,
    fallbacks: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    /// Types given a second fallback (`KernelError::DuplicateFallback` at build).
    pub(crate) duplicate_fallbacks: Vec<&'static str>,
}

impl Intents {
    pub(crate) fn on<I: 'static>(&mut self, f: IntentFn<I>) {
        self.handlers.entry(TypeId::of::<I>()).or_default().push(Box::new(f));
    }

    pub(crate) fn fallback<I: 'static>(&mut self, f: IntentFn<I>) {
        if self.fallbacks.insert(TypeId::of::<I>(), Box::new(f)).is_some() {
            self.duplicate_fallbacks.push(std::any::type_name::<I>());
        }
    }

    /// `I`'s handlers in registration order, then its fallback.
    pub(crate) fn chain<I: 'static>(&self) -> impl Iterator<Item = IntentFn<I>> + '_ {
        let id = TypeId::of::<I>();
        let handlers = self.handlers.get(&id).into_iter().flatten();
        handlers.chain(self.fallbacks.get(&id)).filter_map(|f| f.downcast_ref::<IntentFn<I>>().copied())
    }

    /// How many handlers `I` has, its fallback not counted.
    pub(crate) fn handlers<I: 'static>(&self) -> usize {
        self.handlers.get(&TypeId::of::<I>()).map_or(0, Vec::len)
    }
}
