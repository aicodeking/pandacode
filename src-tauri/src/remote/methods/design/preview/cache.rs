//! The last few phone preview renders, shared by every device.
//!
//! A phone downloads a preview in pages, each naming the render's `key`; a later page is
//! served from this cache. With [`KEEP`] entries shared across devices, another phone's
//! renders could evict an image mid-download and force a fresh Chrome render. So each
//! device pins the render it is downloading until its last page (or for [`PIN_TTL`] after
//! its latest page, if it stops): eviction passes over pinned entries, and up to
//! [`MAX_PINNED_EXTRA`] of them may sit above [`KEEP`]. A device holds one pin at a time.
use super::{Image, Page};
use crate::remote::methods::files::Target;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Renders kept for every device together.
pub(super) const KEEP: usize = 4;
/// Pinned renders the cache may hold above [`KEEP`]; past that the oldest goes anyway.
pub(super) const MAX_PINNED_EXTRA: usize = 4;
/// How long a download's pin outlives its latest page.
pub(super) const PIN_TTL: Duration = Duration::from_secs(60);

/// The process-wide cache.
pub(super) static RENDERS: Mutex<Renders> = Mutex::new(Renders::new());

/// Cached renders, indexed by the pinned file version, oldest first, and each device's pin.
pub(super) struct Renders {
    pub(super) entries: Vec<(String, Image)>,
    /// Device id → its active download and original checkout/board request.
    pins: Option<HashMap<String, Download>>,
}

struct Download {
    target: Target,
    name: String,
    key: String,
    next_offset: usize,
    attempted: bool,
    until: Instant,
}

impl Download {
    fn matches(&self, page: Page<'_>, key: &str) -> bool {
        &self.target == page.target && self.name == page.name && self.key == key
    }
}

impl Renders {
    pub(super) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            pins: None,
        }
    }

    fn pins(&mut self) -> &mut HashMap<String, Download> {
        self.pins.get_or_insert_with(HashMap::new)
    }

    /// Drops pins that have lapsed at `now`.
    fn expire_pins(&mut self, now: Instant) {
        self.pins().retain(|_, download| download.until > now);
    }

    fn is_pinned(&self, key: &str) -> bool {
        self.pins
            .as_ref()
            .is_some_and(|pins| pins.values().any(|download| download.key == key))
    }

    /// The cached image `key` whose version starts with `version_prefix`.
    pub(super) fn find(&self, version_prefix: &str, key: &str) -> Option<Image> {
        self.entries
            .iter()
            .find(|(version, image)| image.key == key && version.starts_with(version_prefix))
            .map(|(_, image)| image.clone())
    }

    /// Matches a live pin and reserves the single free attempt at its next page. Returning
    /// `Some(false)` permits charged retries to use the same cached image.
    pub(super) fn continuation(
        &mut self,
        page: Page<'_>,
        key: &str,
        device: &str,
        now: Instant,
    ) -> Option<bool> {
        if !self.entries.iter().any(|(_, image)| image.key == key) {
            return None;
        }
        let download = self.pins.as_mut()?.get_mut(device)?;
        if !download.matches(page, key) || download.until <= now {
            return None;
        }
        let free = page.offset == download.next_offset && !download.attempted;
        download.attempted |= free;
        Some(free)
    }

    /// Keeps `image` as the newest entry and evicts down to [`KEEP`], oldest unpinned
    /// first. The new entry itself is never the one evicted.
    pub(super) fn remember(&mut self, version: String, image: Image, now: Instant) {
        self.expire_pins(now);
        self.entries.retain(|(v, _)| *v != version);
        self.entries.push((version, image));
        while self.entries.len() > KEEP {
            let older = self.entries.len() - 1;
            let unpinned = self.entries[..older]
                .iter()
                .position(|(_, image)| !self.is_pinned(&image.key));
            match unpinned {
                Some(index) => {
                    self.entries.remove(index);
                }
                None if self.entries.len() > KEEP + MAX_PINNED_EXTRA => {
                    self.entries.remove(0);
                }
                None => break,
            }
        }
    }

    /// A first page starts a pin. Only the expected next page can advance or release it.
    pub(super) fn track_download(
        &mut self,
        page: Page<'_>,
        device: &str,
        key: &str,
        next_offset: Option<usize>,
        now: Instant,
    ) {
        self.expire_pins(now);
        if let Some(download) = self.pins().get_mut(device).filter(|pin| pin.matches(page, key)) {
            if page.offset == download.next_offset {
                if let Some(next_offset) = next_offset.filter(|next| *next > page.offset) {
                    download.next_offset = next_offset;
                    download.attempted = false;
                    download.until = now + PIN_TTL;
                } else {
                    self.pins().remove(device);
                }
            }
        } else if page.offset == 0 {
            self.pins().remove(device);
            if let Some(next_offset) = next_offset.filter(|next| *next > 0) {
                self.pins().insert(device.to_owned(), Download {
                    target: page.target.clone(),
                    name: page.name.to_owned(),
                    key: key.to_owned(),
                    next_offset,
                    attempted: false,
                    until: now + PIN_TTL,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn image(key: &str) -> Image {
        Image {
            data: Arc::new(format!("PNG {key}")),
            key: key.to_owned(),
            checkout_id: "checkout".into(),
            modified: 1,
            render_revision: "revision".into(),
            elements: Default::default(),
        }
    }

    fn remember(renders: &mut Renders, key: &str, now: Instant) {
        renders.remember(format!("version-{key}"), image(key), now);
    }

    fn cached(renders: &Renders, key: &str) -> bool {
        renders.find("version-", key).is_some()
    }

    #[test]
    fn continuations_require_the_live_device_and_checkout_board_request() {
        let mut renders = Renders::new();
        let target = Target::Project("checkout".into());
        let page = Page { target: &target, name: "home.html", offset: 0 };
        let next = Page { offset: 4, ..page };
        let now = Instant::now();
        remember(&mut renders, "a", now);
        renders.track_download(page, "phone-a", "a", Some(4), now);
        assert_eq!(renders.continuation(page, "a", "phone-a", now), Some(false));
        assert_eq!(renders.continuation(next, "a", "phone-a", now), Some(true));
        assert_eq!(renders.continuation(next, "a", "phone-a", now), Some(false));
        assert_eq!(renders.continuation(Page { offset: 8, ..page }, "a", "phone-a", now), Some(false));
        let other = Target::Task("checkout".into());
        for (request, key, device, at) in [
            (Page { name: "other.html", ..next }, "a", "phone-a", now),
            (next, "a", "phone-b", now),
            (Page { target: &other, ..next }, "a", "phone-a", now),
            (next, "b", "phone-a", now),
            (next, "a", "phone-a", now + PIN_TTL),
        ] {
            assert_eq!(renders.continuation(request, key, device, at), None);
        }
        renders.track_download(next, "phone-a", "a", None, now);
        assert_eq!(renders.continuation(next, "a", "phone-a", now), None);
    }

    #[test]
    fn other_devices_cannot_evict_a_render_mid_download() {
        let mut renders = Renders::new();
        let target = Target::Project("checkout".into());
        let page = Page { target: &target, name: "home.html", offset: 0 };
        let next = Page { offset: 4, ..page };
        let start = Instant::now();
        remember(&mut renders, "a", start);
        renders.track_download(page, "phone-a", "a", Some(4), start);
        // Another phone renders more than the cache keeps.
        for key in ["b1", "b2", "b3", "b4", "b5"] {
            remember(&mut renders, key, start);
        }
        assert!(cached(&renders, "a"));
        assert_eq!(renders.entries.len(), KEEP);
        assert!(!cached(&renders, "b1") && cached(&renders, "b5"));
        // Each later page refreshes the pin.
        let later = start + PIN_TTL / 2;
        renders.track_download(next, "phone-a", "a", Some(8), later);
        remember(&mut renders, "b6", start + PIN_TTL);
        assert!(cached(&renders, "a"));
        // The last page releases it, and the next render may evict it.
        renders.track_download(Page { offset: 8, ..page }, "phone-a", "a", None, later);
        remember(&mut renders, "b7", later);
        assert!(!cached(&renders, "a"));
    }

    #[test]
    fn an_abandoned_download_pin_lapses() {
        let mut renders = Renders::new();
        let target = Target::Project("checkout".into());
        let page = Page { target: &target, name: "home.html", offset: 0 };
        let next = Page { offset: 4, ..page };
        let start = Instant::now();
        remember(&mut renders, "a", start);
        renders.track_download(page, "phone-a", "a", Some(4), start);
        for key in ["b1", "b2", "b3", "b4"] {
            remember(&mut renders, key, start);
        }
        assert!(cached(&renders, "a"));
        // Replaying the first page, even when paid, does not renew the pin.
        renders.track_download(page, "phone-a", "a", Some(4), start + PIN_TTL / 2);
        assert_eq!(renders.continuation(next, "a", "phone-a", start + PIN_TTL), None);
        remember(&mut renders, "b5", start + PIN_TTL);
        assert!(!cached(&renders, "a"));
        assert_eq!(renders.entries.len(), KEEP);
    }

    #[test]
    fn pins_hold_one_render_per_device_and_the_cache_stays_bounded() {
        let mut renders = Renders::new();
        let target = Target::Project("checkout".into());
        let page = Page { target: &target, name: "home.html", offset: 0 };
        let now = Instant::now();
        // A device moving to another render releases its previous pin.
        remember(&mut renders, "first", now);
        renders.track_download(page, "phone-a", "first", Some(4), now);
        remember(&mut renders, "second", now);
        renders.track_download(page, "phone-a", "second", Some(4), now);
        for key in ["c1", "c2", "c3", "c4"] {
            remember(&mut renders, key, now);
        }
        assert!(!cached(&renders, "first") && cached(&renders, "second"));
        // Many devices pinning at once may grow the cache only to its hard bound.
        for device in 0..KEEP + MAX_PINNED_EXTRA + 3 {
            let key = format!("d{device}");
            remember(&mut renders, &key, now);
            renders.track_download(page, &device.to_string(), &key, Some(4), now);
        }
        assert_eq!(renders.entries.len(), KEEP + MAX_PINNED_EXTRA);
        // The newest render is kept even when every older entry is pinned.
        let newest = format!("d{}", KEEP + MAX_PINNED_EXTRA + 2);
        assert!(cached(&renders, &newest));
    }
}
