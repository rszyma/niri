//! `xx_presentation_deadline_v1`: the latest time a content update could have been committed, as
//! the `content_update_deadline` event of wayland-protocols merge request !454 would report it.

use std::mem;
use std::time::Duration;

use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::wayland::compositor::{with_states, Cacheable, SurfaceData};
use smithay::wayland::{Dispatch2, GlobalData, GlobalDispatch2};
use xx_presentation_deadline_feedback_v1::XxPresentationDeadlineFeedbackV1 as Feedback;
use xx_presentation_deadline_manager_v1::XxPresentationDeadlineManagerV1 as Manager;

use super::raw::presentation_deadline::v1::server::{
    xx_presentation_deadline_feedback_v1, xx_presentation_deadline_manager_v1,
};

const VERSION: u32 = 1;

pub struct PresentationDeadlineState;

pub struct PresentationDeadlineGlobalData {
    filter: Box<dyn for<'c> Fn(&'c Client) -> bool + Send + Sync>,
}

impl PresentationDeadlineState {
    pub fn new<D, F>(display: &DisplayHandle, filter: F) -> Self
    where
        D: GlobalDispatch<Manager, PresentationDeadlineGlobalData>,
        D: Dispatch<Manager, GlobalData>,
        D: Dispatch<Feedback, GlobalData>,
        D: 'static,
        F: for<'c> Fn(&'c Client) -> bool + Send + Sync + 'static,
    {
        let global_data = PresentationDeadlineGlobalData {
            filter: Box::new(filter),
        };
        display.create_global::<D, Manager, _>(VERSION, global_data);
        Self
    }
}

impl<D> GlobalDispatch2<Manager, D> for PresentationDeadlineGlobalData
where
    D: Dispatch<Manager, GlobalData>,
{
    fn bind(
        &self,
        _state: &mut D,
        _handle: &DisplayHandle,
        _client: &Client,
        manager: New<Manager>,
        data_init: &mut DataInit<'_, D>,
    ) {
        data_init.init(manager, GlobalData);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.filter)(client)
    }
}

impl<D> Dispatch2<Manager, D> for GlobalData
where
    D: Dispatch<Feedback, GlobalData>,
{
    fn request(
        &self,
        _state: &mut D,
        _client: &Client,
        _resource: &Manager,
        request: <Manager as Resource>::Request,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            xx_presentation_deadline_manager_v1::Request::Destroy => (),
            xx_presentation_deadline_manager_v1::Request::Feedback { surface, callback } => {
                let callback = data_init.init(callback, GlobalData);
                with_states(&surface, |states| {
                    states
                        .cached_state
                        .get::<DeadlineCachedState>()
                        .pending()
                        .callbacks
                        .push(callback);
                });
            }
        }
    }
}

impl<D> Dispatch2<Feedback, D> for GlobalData {
    fn request(
        &self,
        _state: &mut D,
        _client: &Client,
        _resource: &Feedback,
        _request: <Feedback as Resource>::Request,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        // The feedback object has no requests.
    }
}

/// Deadline feedbacks requested for a surface's content update, like smithay's
/// `PresentationFeedbackCachedState`.
#[derive(Debug, Default)]
struct DeadlineCachedState {
    callbacks: Vec<Feedback>,
}

impl Cacheable for DeadlineCachedState {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        Self {
            callbacks: mem::take(&mut self.callbacks),
        }
    }

    fn merge_into(mut self, into: &mut Self, _dh: &DisplayHandle) {
        // A subsurface tree may merge the same state several times; only a commit with feedbacks
        // replaces the earlier ones.
        if self.callbacks.is_empty() {
            return;
        }
        // A content update that was superseded before it was presented is discarded.
        for callback in mem::replace(&mut into.callbacks, mem::take(&mut self.callbacks)) {
            callback.discarded();
        }
    }
}

impl Drop for DeadlineCachedState {
    fn drop(&mut self) {
        for callback in self.callbacks.drain(..) {
            callback.discarded();
        }
    }
}

/// The deadline feedbacks of the content updates in one frame. Dropping it without
/// `presented()` discards them.
#[derive(Debug, Default)]
pub struct DeadlineFeedbacks {
    callbacks: Vec<Feedback>,
    deadline: Duration,
}

impl DeadlineFeedbacks {
    /// Takes the feedbacks of the content update that `surface` shows now.
    pub fn take_from(&mut self, states: &SurfaceData) {
        let mut cached = states.cached_state.get::<DeadlineCachedState>();
        self.callbacks.append(&mut cached.current().callbacks);
    }

    /// Sets the deadline before the presentation time, for `presented()`.
    pub fn set_deadline(&mut self, deadline: Duration) {
        self.deadline = deadline;
    }

    pub fn presented(mut self) {
        let nsec = u32::try_from(self.deadline.as_nanos()).unwrap_or(u32::MAX);
        for callback in self.callbacks.drain(..) {
            callback.content_update_deadline(nsec);
        }
    }
}

impl Drop for DeadlineFeedbacks {
    fn drop(&mut self) {
        for callback in self.callbacks.drain(..) {
            callback.discarded();
        }
    }
}
