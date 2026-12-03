use notify_channels::{DesktopNotice, DesktopSink};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Bridge(Mutex<Option<Receiver>>);

struct Receiver {
    id: String,
    expires: Instant,
    pending: VecDeque<DesktopNotice>,
}

impl Bridge {
    pub fn register(&self, id: &str, lease: Duration) {
        let mut state = self.0.lock().expect("Desktop mailbox");
        let now = Instant::now();
        match state.as_mut() {
            Some(receiver) if receiver.id == id && receiver.expires > now => {
                receiver.expires = now + lease
            }
            Some(receiver) if receiver.expires > now => (),
            _ => {
                *state = Some(Receiver {
                    id: id.into(),
                    expires: now + lease,
                    pending: VecDeque::new(),
                })
            }
        }
    }

    pub fn unregister(&self, id: &str) {
        let mut state = self.0.lock().expect("Desktop mailbox");
        if state.as_ref().is_some_and(|receiver| receiver.id == id) {
            *state = None;
        }
    }

    pub fn take(&self, id: &str) -> Vec<DesktopNotice> {
        let mut state = self.0.lock().expect("Desktop mailbox");
        state
            .as_mut()
            .filter(|receiver| receiver.id == id && receiver.expires > Instant::now())
            .map_or_else(Vec::new, |receiver| receiver.pending.drain(..).collect())
    }

    pub fn sink(self: &Arc<Self>) -> Option<DesktopSink> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let bridge = self.clone();
        Some(Arc::new(move |notice| bridge.push(notice)))
    }

    fn push(&self, mut notice: DesktopNotice) -> bool {
        let mut state = self.0.lock().expect("Desktop mailbox");
        let Some(receiver) = state
            .as_mut()
            .filter(|receiver| receiver.expires > Instant::now() && receiver.pending.len() < 32)
        else {
            return false;
        };
        // The complete mailbox must fit in one IPC frame with JSON escaping.
        truncate(&mut notice.title, 256);
        truncate(&mut notice.body, 2048);
        receiver.pending.push_back(notice);
        true
    }
}

fn truncate(value: &mut String, bytes: usize) {
    if value.len() <= bytes {
        return;
    }
    let end = (0..=bytes)
        .rev()
        .find(|index| value.is_char_boundary(*index))
        .unwrap_or(0);
    value.truncate(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_is_bounded_and_tied_to_one_live_receiver() {
        let bridge = Bridge::default();
        let message = DesktopNotice {
            title: "研究".repeat(100),
            body: "test".into(),
        };
        assert!(!bridge.push(message.clone()));
        bridge.register("receiver-1", Duration::from_secs(1));
        bridge.register("receiver-2", Duration::from_secs(1));
        for _ in 0..32 {
            assert!(bridge.push(message.clone()));
        }
        assert!(!bridge.push(message.clone()));
        assert!(bridge.take("receiver-2").is_empty());
        let pending = bridge.take("receiver-1");
        assert_eq!(pending.len(), 32);
        assert!(pending[0].title.len() <= 256);
        bridge.unregister("receiver-1");
        assert!(!bridge.push(message));
    }
}
