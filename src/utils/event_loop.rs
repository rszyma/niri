//! Event loop handle that notes when a callback could have changed the state.

use calloop::{EventSource, Idle, InsertError, RegistrationToken};

use crate::niri::State;

/// Wrapper over calloop's `LoopHandle` that requests a full refresh when a callback runs.
#[derive(Debug, Clone)]
pub struct LoopHandle<'l>(calloop::LoopHandle<'l, State>);

impl<'l> LoopHandle<'l> {
    pub fn new(handle: calloop::LoopHandle<'l, State>) -> Self {
        Self(handle)
    }

    /// Returns the calloop handle, whose callbacks must request the refresh themselves.
    pub fn untracked(&self) -> &calloop::LoopHandle<'l, State> {
        &self.0
    }

    pub fn insert_source<S, F>(
        &self,
        source: S,
        mut callback: F,
    ) -> Result<RegistrationToken, InsertError<S>>
    where
        S: EventSource + 'l,
        F: FnMut(S::Event, &mut S::Metadata, &mut State) -> S::Ret + 'l,
    {
        self.0.insert_source(source, move |event, metadata, state| {
            state.niri.request_refresh();
            callback(event, metadata, state)
        })
    }

    pub fn insert_idle<F: FnOnce(&mut State) + 'l>(&self, callback: F) -> Idle<'l> {
        self.0.insert_idle(move |state| {
            state.niri.request_refresh();
            callback(state)
        })
    }

    pub fn remove(&self, token: RegistrationToken) {
        self.0.remove(token);
    }
}
