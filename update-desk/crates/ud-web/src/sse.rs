//! The assistant panel's event stream (DESIGN 7.6; PLAN Task 19).
//!
//! Each browser connection has its own bounded queue: by default 256
//! events or 1 MiB. Publishing never waits: a connection whose queue is
//! full is dropped, and the browser is sent one final `reset` event and
//! reloads the transcript. So the Pi reader is never held up by a slow
//! browser. Everything published is already redacted.
//!
//! Each connection belongs to a session: before every event and every
//! keep-alive it checks that the session still exists, and ends when it
//! does not (review P124-C2), so a browser signed out by a password being
//! turned on stops receiving at once.

use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::sse::Event;
use futures_util::Stream;
use serde_json::Value;
use tokio::sync::mpsc;

/// What a reset says.
pub(crate) const RESET: &str = "stream reset";

/// A connection's bounds.
#[derive(Debug, Clone, Copy)]
pub struct StreamBounds {
    pub events: usize,
    pub bytes: usize,
}

impl Default for StreamBounds {
    fn default() -> StreamBounds {
        StreamBounds {
            events: 256,
            bytes: 1024 * 1024,
        }
    }
}

struct Sub {
    tx: mpsc::Sender<Arc<str>>,
    queued: Arc<AtomicUsize>,
    reset: Arc<AtomicBool>,
}

/// The connections events go to.
pub(crate) struct Hub {
    subs: Mutex<Vec<Sub>>,
    bounds: StreamBounds,
}

/// One connection's end of the hub.
pub(crate) struct Subscription {
    rx: mpsc::Receiver<Arc<str>>,
    queued: Arc<AtomicUsize>,
    reset: Arc<AtomicBool>,
}

impl Hub {
    pub(crate) fn new(bounds: StreamBounds) -> Hub {
        Hub {
            subs: Mutex::new(Vec::new()),
            bounds,
        }
    }

    pub(crate) fn subscribe(&self) -> Subscription {
        let (tx, rx) = mpsc::channel(self.bounds.events.max(1));
        let queued = Arc::new(AtomicUsize::new(0));
        let reset = Arc::new(AtomicBool::new(false));
        self.lock().push(Sub {
            tx,
            queued: queued.clone(),
            reset: reset.clone(),
        });
        Subscription { rx, queued, reset }
    }

    /// Sends `event` to every connection that has room for it; the others
    /// are reset. Never waits.
    pub(crate) fn publish(&self, event: &Value) {
        let text: Arc<str> = event.to_string().into();
        let len = text.len();
        self.lock().retain(|s| {
            if s.tx.is_closed() {
                return false;
            }
            let held = s.queued.fetch_add(len, Ordering::SeqCst) + len;
            let sent = held <= self.bounds.bytes && s.tx.try_send(text.clone()).is_ok();
            if !sent {
                s.queued.fetch_sub(len, Ordering::SeqCst);
                // Dropping the sender ends the connection after its reset.
                s.reset.store(true, Ordering::SeqCst);
            }
            sent
        });
    }

    /// How many connections are open.
    pub(crate) fn connections(&self) -> usize {
        self.lock().iter().filter(|s| !s.tx.is_closed()).count()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Sub>> {
        self.subs.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Subscription {
    /// The connection's events; a reset is the last one. An idle
    /// connection gets a keep-alive comment every `keep_alive`. Before
    /// anything is sent, `alive` is asked whether the connection's session
    /// still exists; when it does not, the stream ends with nothing more.
    pub(crate) fn into_stream(
        self,
        alive: impl Fn() -> bool + Send + Sync + 'static,
        keep_alive: Duration,
    ) -> impl Stream<Item = Result<Event, Infallible>> + Send {
        let alive = Arc::new(alive);
        futures_util::stream::unfold(Some(self), move |sub| {
            let alive = alive.clone();
            async move {
                let mut sub = sub?;
                let reset = || Some((Ok(Event::default().event("reset").data(RESET)), None));
                let next = if sub.reset.load(Ordering::SeqCst) {
                    None
                } else {
                    // `recv` is cancel-safe: a keep-alive loses no event.
                    tokio::select! {
                        m = sub.rx.recv() => Some(m),
                        () = tokio::time::sleep(keep_alive) => None,
                    }
                };
                if !alive() {
                    return None;
                }
                match next {
                    None if sub.reset.load(Ordering::SeqCst) => reset(),
                    None => Some((Ok(Event::default().comment("keep-alive")), Some(sub))),
                    Some(Some(text)) => {
                        sub.queued.fetch_sub(text.len(), Ordering::SeqCst);
                        if sub.reset.load(Ordering::SeqCst) {
                            return reset();
                        }
                        Some((Ok(Event::default().data(&*text)), Some(sub)))
                    }
                    Some(None) if sub.reset.load(Ordering::SeqCst) => reset(),
                    Some(None) => None,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use serde_json::json;

    const KEEP: Duration = Duration::from_secs(15);

    fn always() -> bool {
        true
    }

    /// A connection that is never read is reset once its queue is full;
    /// publishing goes on for the others without waiting.
    #[tokio::test]
    async fn full_queue_resets_only_that_connection() {
        let hub = Hub::new(StreamBounds {
            events: 4,
            bytes: 1 << 20,
        });
        let stuck = hub.subscribe();
        let reading = hub.subscribe();
        let mut reading = Box::pin(reading.into_stream(always, KEEP));
        for i in 0..10 {
            hub.publish(&json!({ "i": i }));
            assert!(reading.next().await.is_some());
        }
        assert_eq!(hub.connections(), 1);
        // The stuck one gets its queued events' place taken by the reset.
        let events: Vec<_> = stuck.into_stream(always, KEEP).collect().await;
        assert_eq!(events.len(), 1);
    }

    #[tokio::test]
    async fn byte_bound_resets() {
        let hub = Hub::new(StreamBounds {
            events: 256,
            bytes: 64,
        });
        let sub = hub.subscribe();
        hub.publish(&json!({ "t": "x".repeat(40) }));
        assert_eq!(hub.connections(), 1);
        hub.publish(&json!({ "t": "y".repeat(40) }));
        assert_eq!(hub.connections(), 0);
        let events: Vec<_> = sub.into_stream(always, KEEP).collect().await;
        assert_eq!(events.len(), 1, "only the reset");
    }

    /// A connection waiting with nothing queued still gets its reset when
    /// one event is too large for it.
    #[tokio::test]
    async fn reset_while_waiting() {
        let hub = std::sync::Arc::new(Hub::new(StreamBounds {
            events: 256,
            bytes: 16,
        }));
        let sub = hub.subscribe();
        let reader =
            tokio::spawn(async move { sub.into_stream(always, KEEP).collect::<Vec<_>>().await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        hub.publish(&json!({ "t": "x".repeat(40) }));
        let events = tokio::time::timeout(std::time::Duration::from_secs(5), reader)
            .await
            .expect("the stream ended")
            .unwrap();
        assert_eq!(events.len(), 1, "the reset");
    }

    /// A connection whose session ended gets no further event, and ends.
    #[tokio::test]
    async fn ended_session_gets_no_event() {
        let hub = Hub::new(StreamBounds::default());
        let live = Arc::new(AtomicBool::new(true));
        let flag = live.clone();
        let mut sub = Box::pin(
            hub.subscribe()
                .into_stream(move || flag.load(Ordering::SeqCst), KEEP),
        );
        hub.publish(&json!({ "i": 1 }));
        assert!(sub.next().await.is_some());
        live.store(false, Ordering::SeqCst);
        hub.publish(&json!({ "i": 2 }));
        let rest = tokio::time::timeout(Duration::from_secs(5), sub.collect::<Vec<_>>())
            .await
            .expect("the stream ended");
        assert!(rest.is_empty(), "nothing after the session ended");
        assert_eq!(hub.connections(), 0);
    }

    /// An idle connection checks its session at each keep-alive.
    #[tokio::test]
    async fn keep_alive_checks_the_session() {
        let hub = Hub::new(StreamBounds::default());
        let live = Arc::new(AtomicBool::new(true));
        let flag = live.clone();
        let mut sub = Box::pin(hub.subscribe().into_stream(
            move || flag.load(Ordering::SeqCst),
            Duration::from_millis(20),
        ));
        assert!(sub.next().await.is_some(), "a keep-alive");
        live.store(false, Ordering::SeqCst);
        let end = tokio::time::timeout(Duration::from_secs(5), sub.next())
            .await
            .expect("the stream ended");
        assert!(end.is_none());
    }
}
