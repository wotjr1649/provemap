#[cfg(test)]
use super::loss_provenance::Cause;
use crate::store::native::{Endpoint, Registration};
use notify::{Event, EventKind, event::ModifyKind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::Duration;

pub(super) const BATCHES: usize = 256;
pub(super) const PATHS: usize = 16;
pub(super) const BYTES: usize = 16 * 1024;

#[derive(Default)]
struct Ingress {
    retained: AtomicUsize,
    lost: AtomicBool,
    closed: AtomicBool,
}

struct Reservation(Arc<Ingress>);

impl Reservation {
    fn try_acquire(ingress: &Arc<Ingress>) -> Option<Self> {
        match ingress
            .retained
            .try_update(Ordering::AcqRel, Ordering::Acquire, |retained| {
                (retained < BATCHES).then_some(retained + 1)
            }) {
            Ok(_previous) => {
                #[cfg(test)]
                super::loss_provenance::occupancy(_previous + 1);
                Some(Self(ingress.clone()))
            }
            Err(_refused) => {
                // Review 93-B2: the occupancy that refused this reservation, before the caller raises the loss.
                #[cfg(test)]
                super::loss_provenance::raised(Cause::ReservationExhausted, _refused as u64, 0);
                None
            }
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.retained.fetch_sub(1, Ordering::AcqRel);
    }
}

// Fixed metadata: at most 64 B per endpoint and per batch, so at most 272 KiB over the whole ingress.
const _: () = assert!(size_of::<Endpoint>() <= 64 && size_of::<NativeBatch>() <= 64);

/// The identity evidence a native producer reports with one batch's paths, endpoint for path.
#[derive(Debug)]
pub(crate) struct NativeBatch {
    pub registration: Registration,
    pub endpoints: Box<[Endpoint]>,
    /// Sent by the test provider S-T, never by the adapter (the S-R provenance label `simulated`).
    #[cfg(test)]
    pub simulated: bool,
}

pub(super) struct Batch {
    pub paths: Box<[Box<Path>]>,
    pub modified: bool,
    /// The reported event kind, which gives each path its name-only role (plan v3 §2.2).
    pub kind: EventKind,
    /// The identity evidence of a native producer, which the consumer verifies before using (plan v3 §2.2).
    pub native: Option<Box<NativeBatch>>,
    _reservation: Reservation,
}

#[derive(Clone)]
pub struct EventSender {
    send: SyncSender<Batch>,
    ingress: Arc<Ingress>,
}

#[derive(Debug, thiserror::Error)]
#[error("the watcher event consumer disconnected")]
pub struct Disconnected;

pub struct Events {
    receive: Receiver<Batch>,
    ingress: Arc<Ingress>,
}

pub fn event_channel() -> (EventSender, Events) {
    let (send, receive) = sync_channel(BATCHES);
    let ingress = Arc::new(Ingress::default());
    (
        EventSender {
            send,
            ingress: ingress.clone(),
        },
        Events { receive, ingress },
    )
}

impl EventSender {
    /// Drops an entire event on pressure or loss, retaining the reconciliation obligation independently.
    pub fn send(&self, incoming: notify::Result<Event>) -> Result<(), Disconnected> {
        self.send_with(incoming, None)
    }

    /// Sends a native producer's record: `send`'s bounds, with its identity evidence attached.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn send_native(
        &self,
        event: Event,
        native: NativeBatch,
    ) -> Result<(), Disconnected> {
        self.send_with(Ok(event), Some(Box::new(native)))
    }

    /// Raises the sticky loss without sending anything.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn raise_loss(&self) {
        self.lost();
    }

    fn send_with(
        &self,
        incoming: notify::Result<Event>,
        native: Option<Box<NativeBatch>>,
    ) -> Result<(), Disconnected> {
        if self.ingress.closed.load(Ordering::Acquire) {
            return Err(Disconnected);
        }
        #[cfg(test)]
        super::loss_provenance::offered(native.is_some());
        let Ok(event) = incoming else {
            #[cfg(test)]
            self.provenance(Cause::BackendError, 0);
            self.lost();
            return Ok(());
        };
        if event.need_rescan() || event.paths.len() > PATHS {
            #[cfg(test)]
            self.provenance(
                if event.need_rescan() {
                    Cause::Rescan
                } else {
                    Cause::TooManyPaths
                },
                event.paths.len(),
            );
            self.lost();
            return Ok(());
        }
        // Identity evidence is endpoint for path, so it never exceeds the path bound.
        if let Some(native) = &native
            && (native.endpoints.len() != event.paths.len() || native.endpoints.len() > PATHS)
        {
            #[cfg(test)]
            self.provenance(Cause::EndpointMismatch, native.endpoints.len());
            self.lost();
            return Ok(());
        }
        let mut bytes = 0;
        for path in &event.paths {
            let len = path.as_os_str().as_encoded_bytes().len();
            if len > BYTES - bytes {
                #[cfg(test)]
                self.provenance(Cause::TooManyBytes, event.paths.len());
                self.lost();
                return Ok(());
            }
            bytes += len;
        }
        let Some(reservation) = Reservation::try_acquire(&self.ingress) else {
            self.lost();
            return Ok(());
        };
        let modified = matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Any | ModifyKind::Data(_) | ModifyKind::Metadata(_))
        );
        let batch = Batch {
            kind: event.kind,
            paths: event
                .paths
                .into_iter()
                .map(|path| path.into_boxed_path())
                .collect(),
            modified,
            native,
            _reservation: reservation,
        };
        match self.send.try_send(batch) {
            Ok(()) => {
                #[cfg(test)]
                super::loss_provenance::accepted();
                Ok(())
            }
            Err(TrySendError::Full(_)) => {
                #[cfg(test)]
                self.provenance(Cause::ChannelFull, 0);
                self.lost();
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => Err(Disconnected),
        }
    }

    fn lost(&self) {
        self.ingress.lost.store(true, Ordering::Release);
    }

    /// Review 92 §4: records an ingress loss's cause with the retained occupancy sampled just after the refusal.
    #[cfg(test)]
    fn provenance(&self, cause: Cause, count: usize) {
        super::loss_provenance::raised(
            cause,
            self.ingress.retained.load(Ordering::Acquire) as u64,
            count as u64,
        );
    }
}

impl Events {
    pub(super) fn receive(&self, timeout: Duration) -> Result<Batch, RecvTimeoutError> {
        self.receive.recv_timeout(timeout)
    }

    pub(super) fn take_loss(&self) -> bool {
        self.ingress.lost.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.ingress.closed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{Flag, RenameMode};
    use std::path::PathBuf;

    fn rename(paths: impl IntoIterator<Item = PathBuf>) -> Event {
        let mut event = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)));
        for path in paths {
            event = event.add_path(path);
        }
        event
    }

    #[test]
    fn exact_limits_and_spare_capacity_are_enforced_before_retention() {
        let (send, events) = event_channel();
        let mut spare = PathBuf::with_capacity(BYTES * 8);
        spare.push("a".repeat(BYTES / PATHS));
        assert!(spare.capacity() > BYTES);
        let mut paths = vec![spare];
        paths.extend((1..PATHS).map(|_| PathBuf::from("b".repeat(BYTES / PATHS))));
        send.send(Ok(rename(paths))).unwrap();
        let batch = events.receive(Duration::ZERO).unwrap();
        assert_eq!(batch.paths.len(), PATHS);
        assert!(!batch.modified);
        assert!(!events.take_loss());
        let retained: usize = Vec::from(batch.paths)
            .into_iter()
            .map(|path| {
                let bytes = path.as_os_str().as_encoded_bytes().len();
                assert_eq!(path.into_path_buf().capacity(), bytes);
                bytes
            })
            .sum();
        assert_eq!(retained, BYTES);

        for event in [
            rename((0..=PATHS).map(|_| PathBuf::from("x"))),
            rename([PathBuf::from("a".repeat(BYTES)), "b".into()]),
            rename([PathBuf::from("x".repeat(BYTES * 8))]),
            Event::new(EventKind::Other).set_flag(Flag::Rescan),
        ] {
            send.send(Ok(event)).unwrap();
            assert!(events.take_loss());
            assert!(matches!(
                events.receive(Duration::ZERO),
                Err(RecvTimeoutError::Timeout)
            ));
        }
        send.send(Err(notify::Error::generic("backend failed")))
            .unwrap();
        assert!(events.take_loss());
    }

    #[cfg(windows)]
    #[test]
    fn limits_count_wtf8_backing_bytes() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        let (send, events) = event_channel();
        let path = |suffix: usize| {
            let mut wide = vec![0xd800; BYTES / 3];
            wide.extend(std::iter::repeat_n(0x61, suffix));
            PathBuf::from(OsString::from_wide(&wide))
        };
        let exact = path(BYTES % 3);
        assert_eq!(exact.as_os_str().as_encoded_bytes().len(), BYTES);
        send.send(Ok(rename([exact]))).unwrap();
        assert!(events.receive(Duration::ZERO).is_ok());
        send.send(Ok(rename([path(BYTES % 3 + 1)]))).unwrap();
        assert!(events.take_loss());
    }

    #[test]
    fn handoff_owns_a_slot_and_disconnect_drops_every_retained_batch() {
        let (send, events) = event_channel();
        let producer = Reservation::try_acquire(&send.ingress).unwrap();
        for _ in 1..BATCHES {
            send.send(Ok(rename(["a".into(), "b".into()]))).unwrap();
        }
        let active = events.receive(Duration::ZERO).unwrap();
        assert_eq!(send.ingress.retained.load(Ordering::Acquire), BATCHES);
        send.send(Ok(rename(["excess".into()]))).unwrap();
        assert!(events.take_loss());
        assert_eq!(send.ingress.retained.load(Ordering::Acquire), BATCHES);
        drop(active);
        send.send(Ok(rename(["next".into()]))).unwrap();
        assert!(!events.take_loss());
        assert_eq!(send.ingress.retained.load(Ordering::Acquire), BATCHES);
        drop(events);
        assert_eq!(send.ingress.retained.load(Ordering::Acquire), 1);
        drop(producer);
        assert_eq!(send.ingress.retained.load(Ordering::Acquire), 0);
        assert!(send.send(Ok(rename(["closed".into()]))).is_err());

        let (send, events) = event_channel();
        send.send(Ok(rename(["remaining".into()]))).unwrap();
        drop(send);
        drop(events.receive(Duration::ZERO).unwrap());
        assert!(matches!(
            events.receive(Duration::ZERO),
            Err(RecvTimeoutError::Disconnected)
        ));
    }
}
