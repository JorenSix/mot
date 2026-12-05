//! Bounded telemetry with reliable, finite-per-node lifecycle events.

use crate::runtime::FlowEvent;
use std::collections::VecDeque;
use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Maximum queued Monitor/Warning events. New telemetry is discarded when full.
pub const TELEMETRY_CAPACITY: usize = 256;

#[derive(Default)]
struct State {
    events: VecDeque<FlowEvent>,
    telemetry: usize,
    senders: usize,
    closed: bool,
}

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    ready: Condvar,
}

/// Runtime event producer. Only the runtime can publish lifecycle events.
pub struct FlowEventSender(Arc<Queue>);

/// Event consumer for a single running flow.
pub struct FlowEventReceiver(Arc<Queue>);

/// Creates a flow event stream. Monitor and Warning events share a bounded
/// queue and drop new events on overload. Lifecycle events are never dropped:
/// the runtime emits at most four per node, so they are bounded by graph size.
/// Sending never waits for the consumer to drain events.
pub fn event_channel() -> (FlowEventSender, FlowEventReceiver) {
    let queue = Arc::new(Queue::default());
    queue.state.lock().unwrap().senders = 1;
    (FlowEventSender(queue.clone()), FlowEventReceiver(queue))
}

fn is_telemetry(event: &FlowEvent) -> bool {
    matches!(event, FlowEvent::Monitor { .. } | FlowEvent::Warning { .. })
}

impl FlowEventSender {
    pub(crate) fn send(&self, event: FlowEvent) -> Result<(), ()> {
        let mut state = self.0.state.lock().unwrap();
        if state.closed {
            return Err(());
        }
        if is_telemetry(&event) {
            if state.telemetry == TELEMETRY_CAPACITY {
                return Ok(());
            }
            state.telemetry += 1;
        }
        state.events.push_back(event);
        self.0.ready.notify_one();
        Ok(())
    }
}

impl Clone for FlowEventSender {
    fn clone(&self) -> Self {
        self.0.state.lock().unwrap().senders += 1;
        Self(self.0.clone())
    }
}

impl Drop for FlowEventSender {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.senders -= 1;
        self.0.ready.notify_one();
    }
}

fn pop(state: &mut State) -> Option<FlowEvent> {
    let event = state.events.pop_front()?;
    if is_telemetry(&event) {
        state.telemetry -= 1;
    }
    Some(event)
}

impl FlowEventReceiver {
    pub fn try_recv(&self) -> Result<FlowEvent, TryRecvError> {
        let mut state = self.0.state.lock().unwrap();
        pop(&mut state).ok_or(if state.senders == 0 {
            TryRecvError::Disconnected
        } else {
            TryRecvError::Empty
        })
    }

    pub fn try_iter(&self) -> impl Iterator<Item = FlowEvent> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<FlowEvent, RecvTimeoutError> {
        let start = Instant::now();
        let mut state = self.0.state.lock().unwrap();
        loop {
            if let Some(event) = pop(&mut state) {
                return Ok(event);
            }
            if state.senders == 0 {
                return Err(RecvTimeoutError::Disconnected);
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(RecvTimeoutError::Timeout);
            }
            state = self.0.ready.wait_timeout(state, remaining).unwrap().0;
        }
    }
}

impl Drop for FlowEventReceiver {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.closed = true;
        state.events.clear();
        state.telemetry = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_flood_is_bounded_and_lifecycle_survives() {
        let (sender, receiver) = event_channel();
        for i in 0..10_000 {
            sender
                .send(if i % 2 == 0 {
                    FlowEvent::Monitor {
                        node: 1,
                        line: i.to_string(),
                    }
                } else {
                    FlowEvent::Warning {
                        node: 1,
                        message: i.to_string(),
                    }
                })
                .unwrap();
        }
        let error = FlowEvent::Error {
            node: 1,
            message: "failed".into(),
        };
        sender.send(error.clone()).unwrap();
        sender.send(FlowEvent::Stopped { node: 1 }).unwrap();
        let events: Vec<_> = receiver.try_iter().collect();
        assert_eq!(events.len(), TELEMETRY_CAPACITY + 2);
        assert_eq!(events[TELEMETRY_CAPACITY], error);
        sender
            .send(FlowEvent::Monitor {
                node: 1,
                line: "resumed".into(),
            })
            .unwrap();
        assert!(receiver.try_recv().is_ok());
    }

    #[test]
    fn waits_wake_on_events_and_last_sender_disconnect() {
        let (sender, receiver) = event_channel();
        let other = sender.clone();
        drop(sender);
        assert_eq!(
            receiver.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        );
        std::thread::spawn(move || {
            other.send(FlowEvent::Started { node: 1 }).unwrap();
        })
        .join()
        .unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Ok(FlowEvent::Started { node: 1 })
        );
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}
