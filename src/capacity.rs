//! One budget for the memory that expensive answers use, whoever asks for them.
//!
//! An answer is first built with a small limit in the small lane. Only when it does not fit, it is built again with the
//! large limit in the large lane, where few run at a time. A member has a share of each lane, so a small request of one
//! member is answered while another member asks for as much as possible. A place in a lane is held until the answer has
//! been sent. A request that finds no place in time is refused with 503 and Retry-After.
use std::{
    collections::HashMap,
    io,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use crate::{Fault, INVALID, UNAVAILABLE};

/// The bytes that one answer may hold in each lane: once as rows and once as the text that is sent.
pub(crate) const SMALL: usize = 512 * 1024;
pub(crate) const LARGE: usize = 4 * 1024 * 1024;
const SMALL_PLACES: usize = 5;
const LARGE_PLACES: usize = 2;
const SMALL_PLACES_EACH: usize = 3;
const LARGE_PLACES_EACH: usize = 1;
/// Requests of one member that wait for a place.
const WAITING_EACH: usize = 32;
const WAIT: Duration = Duration::from_secs(5);
const SEND: Duration = Duration::from_secs(60);
const RECEIVE: Duration = Duration::from_secs(10);
/// The largest iCalendar text or upload that is read in the small lane.
pub(crate) const SMALL_INPUT: usize = 64 * 1024;

pub(crate) const BUSY: Fault = Fault(
    StatusCode::SERVICE_UNAVAILABLE,
    "CALENDAR_BUSY",
    "Calendar is busy. Try again in a few seconds.",
);
pub(crate) const TOO_LARGE: Fault = Fault(
    StatusCode::UNPROCESSABLE_ENTITY,
    "ANSWER_TOO_LARGE",
    "These events are too large for one answer. Select a shorter date range or fewer events.",
);

pub(crate) type Building<'a, T> = Pin<Box<dyn Future<Output = Result<T, Fault>> + Send + 'a>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Small,
    Large,
}

struct Lanes {
    small: Arc<Semaphore>,
    large: Arc<Semaphore>,
}

impl Lanes {
    fn new(small: usize, large: usize) -> Self {
        Self { small: Arc::new(Semaphore::new(small)), large: Arc::new(Semaphore::new(large)) }
    }

    async fn place(&self, lane: Lane) -> Option<OwnedSemaphorePermit> {
        let lane = if lane == Lane::Small { &self.small } else { &self.large };
        lane.clone().acquire_owned().await.ok()
    }
}

struct Member {
    lanes: Lanes,
    waiting: Arc<Semaphore>,
}

/// A place in a lane.
pub(crate) struct Slot {
    _shared: OwnedSemaphorePermit,
    _own: OwnedSemaphorePermit,
    _member: Arc<Member>,
}

pub(crate) struct Capacity {
    lanes: Lanes,
    members: Mutex<HashMap<Uuid, Weak<Member>>>,
}

impl Capacity {
    pub(crate) fn new() -> Self {
        Self { lanes: Lanes::new(SMALL_PLACES, LARGE_PLACES), members: Mutex::default() }
    }

    fn member(&self, id: Uuid) -> Arc<Member> {
        let mut members = self.members.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(member) = members.get(&id).and_then(Weak::upgrade) {
            return member;
        }
        members.retain(|_, member| member.strong_count() > 0);
        let member = Arc::new(Member {
            lanes: Lanes::new(SMALL_PLACES_EACH, LARGE_PLACES_EACH),
            waiting: Arc::new(Semaphore::new(WAITING_EACH)),
        });
        members.insert(id, Arc::downgrade(&member));
        member
    }

    pub(crate) async fn enter(&self, id: Uuid, lane: Lane) -> Result<Slot, Fault> {
        let member = self.member(id);
        let _waiting = member.waiting.clone().try_acquire_owned().map_err(|_| BUSY)?;
        // The member's own place comes first, so that somebody who waits for it takes none of the shared ones.
        let places = tokio::time::timeout(WAIT, async {
            let own = member.lanes.place(lane).await?;
            Some((own, self.lanes.place(lane).await?))
        });
        let (own, shared) = places.await.map_err(|_| BUSY)?.ok_or(UNAVAILABLE)?;
        Ok(Slot { _shared: shared, _own: own, _member: member })
    }

    /// Build an answer within the limit that `build` is given: the small one first, then the large one.
    pub(crate) async fn measured<'a, T>(
        &self, id: Uuid, build: impl Fn(usize) -> Building<'a, T>,
    ) -> Result<(T, Slot), Fault> {
        let slot = self.enter(id, Lane::Small).await?;
        match build(SMALL).await {
            Err(fault) if fault.1 == TOO_LARGE.1 => drop(slot),
            other => return other.map(|answer| (answer, slot)),
        }
        let slot = self.enter(id, Lane::Large).await?;
        build(LARGE).await.map(|answer| (answer, slot))
    }

    /// Read an import only once it has a place, so that waiting requests hold no uploads.
    pub(crate) async fn receive(&self, id: Uuid, headers: &HeaderMap, body: Body) -> Result<(Bytes, Slot), Fault> {
        let small = headers.get(header::CONTENT_LENGTH).and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok()).is_some_and(|size| size <= SMALL_INPUT);
        let slot = self.enter(id, if small { Lane::Small } else { Lane::Large }).await?;
        let limit = if small { SMALL_INPUT } else { 512 * 1024 };
        let bytes = tokio::time::timeout(RECEIVE, axum::body::to_bytes(body, limit)).await
            .map_err(|_| INVALID)?.map_err(|_| INVALID)?;
        Ok((bytes, slot))
    }
}

/// The bytes that the rows of one answer may still use.
pub(crate) struct Room(usize);

impl Room {
    pub(crate) fn new(limit: usize) -> Self {
        Self(limit)
    }

    pub(crate) fn left(&self) -> usize {
        self.0
    }

    pub(crate) fn take(&mut self, bytes: usize) -> Result<(), Fault> {
        self.0 = self.0.checked_sub(bytes).ok_or(TOO_LARGE)?;
        Ok(())
    }
}

struct Count(usize);

impl io::Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The length of a value as JSON text, without holding the text.
pub(crate) fn json_length(value: &impl Serialize) -> usize {
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_or(usize::MAX / 4, |()| count.0)
}

struct Limited {
    data: Vec<u8>,
    limit: usize,
}

impl io::Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let needed = self.data.len() + bytes.len();
        if needed > self.limit {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        if needed > self.data.capacity() {
            let wanted = (self.data.capacity() * 2).clamp(needed, self.limit);
            self.data.reserve_exact(wanted - self.data.len());
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn json(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, Fault> {
    let mut output = Limited { data: Vec::with_capacity(8 * 1024), limit };
    serde_json::to_writer(&mut output, value).map_err(|error| if error.is_io() { TOO_LARGE } else { UNAVAILABLE })?;
    Ok(output.data)
}

struct Unsent {
    data: Vec<u8>,
    sent: usize,
    _slot: Slot,
}

/// Send an answer and keep its place until it has been sent. A receiver that takes longer than a minute gets an
/// incomplete transfer, and the memory is free again.
pub(crate) fn send(data: Vec<u8>, slot: Slot) -> Body {
    let unsent = Arc::new(Mutex::new(Some(Unsent { data, sent: 0, _slot: slot })));
    let expired = Arc::downgrade(&unsent);
    tokio::spawn(async move {
        tokio::time::sleep(SEND).await;
        if let Some(unsent) = expired.upgrade() {
            unsent.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        }
    });
    Body::from_stream(futures_util::stream::unfold(Some(unsent), |state| async move {
        let unsent = state?;
        let (chunk, last) = {
            let mut held = unsent.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(rest) = held.as_mut() else {
                return Some((Err(io::Error::from(io::ErrorKind::TimedOut)), None));
            };
            let end = rest.data.len().min(rest.sent + 32 * 1024);
            let chunk = Bytes::copy_from_slice(&rest.data[rest.sent..end]);
            rest.sent = end;
            (chunk, end == rest.data.len())
        };
        Some((Ok(chunk), (!last).then_some(unsent)))
    }))
}

pub(crate) fn json_response(data: Vec<u8>, slot: Slot) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], send(data, slot)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block<T>(run: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(run)
    }

    #[test]
    fn one_member_cannot_take_every_place() {
        block(async {
            let capacity = Capacity::new();
            let (busy, other) = (Uuid::new_v4(), Uuid::new_v4());
            let mut held = Vec::new();
            for _ in 0..SMALL_PLACES_EACH {
                held.push(capacity.enter(busy, Lane::Small).await.ok().unwrap());
            }
            held.push(capacity.enter(busy, Lane::Large).await.ok().unwrap());
            for lane in [Lane::Small, Lane::Large] {
                assert_eq!(capacity.enter(busy, lane).await.err().unwrap().1, BUSY.1);
                assert!(capacity.enter(other, lane).await.is_ok());
            }
            held.clear();
            assert!(capacity.enter(busy, Lane::Large).await.is_ok());
        });
    }

    #[test]
    fn an_answer_that_is_too_large_is_built_again_in_the_large_lane() {
        block(async {
            let capacity = Capacity::new();
            let build = |limit| -> Building<usize> {
                Box::pin(async move { if limit < LARGE { Err(TOO_LARGE) } else { Ok(limit) } })
            };
            let (limit, _slot) = capacity.measured(Uuid::new_v4(), build).await.ok().unwrap();
            assert_eq!(limit, LARGE);
            let refused = capacity.measured(Uuid::new_v4(), |_| -> Building<()> { Box::pin(async { Err(TOO_LARGE) }) }).await;
            assert_eq!(refused.err().unwrap().1, TOO_LARGE.1);
        });
    }

    #[test]
    fn text_is_bounded_while_it_is_written() {
        assert!(json(&"x".repeat(98), 100).is_ok());
        assert_eq!(json(&"x".repeat(99), 100).err().unwrap().1, TOO_LARGE.1);
    }

    #[test]
    fn an_answer_that_nobody_reads_gives_its_place_back() {
        block(async {
            let capacity = Capacity::new();
            let member = Uuid::new_v4();
            let slot = capacity.enter(member, Lane::Large).await.ok().unwrap();
            let unread = send(vec![0; 1024 * 1024], slot);
            assert!(capacity.enter(member, Lane::Large).await.is_err());
            tokio::time::sleep(SEND).await;
            assert!(capacity.enter(member, Lane::Large).await.is_ok());
            assert!(axum::body::to_bytes(unread, usize::MAX).await.is_err());
        });
    }
}
