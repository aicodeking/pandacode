use std::sync::{
    atomic::{AtomicPtr, AtomicUsize, Ordering::SeqCst},
    Arc, Mutex,
};

/// Atomically publishes immutable Arc snapshots. Readers pin the pointer only
/// long enough to clone its Arc. Writers defer releasing replaced pointers
/// while a reader may still be acquiring a reference to one of them.
pub(super) struct Published<T> {
    current: AtomicPtr<T>,
    acquiring: AtomicUsize,
    retired: Mutex<Vec<Arc<T>>>,
}

impl<T: Default> Default for Published<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> Published<T> {
    pub(super) fn new(value: T) -> Self {
        Self {
            current: AtomicPtr::new(Arc::into_raw(Arc::new(value)).cast_mut()),
            acquiring: AtomicUsize::new(0),
            retired: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn load(&self) -> Arc<T> {
        self.acquiring.fetch_add(1, SeqCst);
        let ptr = self.current.load(SeqCst);
        // SAFETY: A writer may swap out ptr, but the SeqCst ordering prevents
        // it from releasing the slot's reference until this acquisition ends.
        let value = unsafe {
            Arc::increment_strong_count(ptr);
            Arc::from_raw(ptr)
        };
        self.acquiring.fetch_sub(1, SeqCst);
        value
    }

    pub(super) fn replace(&self, value: T) {
        let mut retired = super::lock(&self.retired);
        self.publish(&mut retired, value);
    }

    pub(super) fn update(&self, change: impl FnOnce(&T) -> T) {
        let mut retired = super::lock(&self.retired);
        let value = change(&self.load());
        self.publish(&mut retired, value);
    }

    fn publish(&self, retired: &mut Vec<Arc<T>>, value: T) {
        let old = self.current.swap(Arc::into_raw(Arc::new(value)).cast_mut(), SeqCst);
        // SAFETY: The swap transfers the slot's single owned reference here.
        retired.push(unsafe { Arc::from_raw(old) });
        // A reader which can have observed an old pointer already incremented
        // acquiring before the swap. Any reader starting after this check sees
        // the new pointer. Existing Arc clones have their own references.
        if self.acquiring.load(SeqCst) == 0 {
            retired.clear();
        }
    }
}

impl<T> Drop for Published<T> {
    fn drop(&mut self) {
        // SAFETY: The current pointer owns one reference. Exclusive access
        // ensures there can be no readers or writers using the slot anymore.
        drop(unsafe { Arc::from_raw(*self.current.get_mut()) });
    }
}

#[test]
fn readers_ignore_writer_lock_and_concurrent_publications_keep_arc_ownership() {
    use std::time::Duration;

    let slot = Arc::new(Published::new((0_u64, vec![0; 16])));
    let writer = super::lock(&slot.retired);
    let (send, receive) = std::sync::mpsc::channel();
    let reader = slot.clone();
    let read = std::thread::spawn(move || send.send(reader.load()).unwrap());
    let first = receive.recv_timeout(Duration::from_millis(500));
    drop(writer);
    read.join().unwrap();
    let first = first.unwrap();
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                let mut previous = 0;
                for _ in 0..20_000 {
                    let current = slot.load();
                    assert!(current.0 >= previous);
                    assert!(current.1.iter().all(|value| *value == current.0));
                    previous = current.0;
                }
            });
        }
        scope.spawn(|| {
            for generation in 1..=10_000 {
                slot.replace((generation, vec![generation; 16]));
            }
        });
    });
    assert_eq!(first.0, 0);
    assert_eq!(slot.load().0, 10_000);
    slot.replace((10_001, vec![10_001; 16]));
    assert!(super::lock(&slot.retired).is_empty());
}
