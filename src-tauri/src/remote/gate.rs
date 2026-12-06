//! Keyed async gates: one holder per key at a time, the others wait their turn; different keys never
//! wait on each other. Used for the SSH tunnel's per-destination start (`tunnel.rs`) and the pairing
//! start per relay (`relay_connect.rs`), so neither holds a global lock across a slow await.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Gates(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

/// Held while its key's work runs; the next waiter for the key goes once it is dropped.
pub(crate) struct Guard<'a> {
    gates: &'a Gates,
    key: String,
    held: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Gates {
    /// Waits until no one else holds `key`, then holds it.
    pub(crate) async fn enter(&self, key: &str) -> Guard<'_> {
        let gate = self.0.lock().unwrap_or_else(|e| e.into_inner()).entry(key.to_owned()).or_default().clone();
        Guard { gates: self, key: key.to_owned(), held: Some(gate.lock_owned().await) }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        drop(self.held.take());
        // Forget the key once nobody holds or waits for it (only the map's own reference is left).
        let mut map = self.gates.0.lock().unwrap_or_else(|e| e.into_inner());
        if map.get(&self.key).is_some_and(|gate| Arc::strong_count(gate) == 1) {
            map.remove(&self.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn one_holder_per_key_and_other_keys_never_wait() {
        let gates = Arc::new(Gates::default());
        let held = gates.enter("a").await;
        // Another key goes at once.
        tokio::time::timeout(Duration::from_millis(200), gates.enter("b")).await.expect("another key never waits");
        // The same key waits until the holder lets go.
        let waiter = {
            let gates = gates.clone();
            tokio::spawn(async move {
                let _second = gates.enter("a").await;
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished(), "the same key waits");
        drop(held);
        tokio::time::timeout(Duration::from_secs(2), waiter).await.expect("goes once released").unwrap();
        assert_eq!(gates.len(), 0, "keys nobody holds are forgotten");
    }
}
