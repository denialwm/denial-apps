//! The photos the gallery may show: all of them, or, while the phone is
//! locked, only those taken since. Everything Camera shows of a photo goes
//! by this list, so a photo that is not in it is nowhere on screen.

use std::ops::Deref;
use std::path::PathBuf;
use std::time::Instant;

/// Newest first.
pub struct Roll {
    photos: Vec<PathBuf>,
    /// When the phone locked, while it is.
    locked: Option<Instant>,
}

impl Deref for Roll {
    type Target = [PathBuf];

    fn deref(&self) -> &[PathBuf] {
        &self.photos
    }
}

impl Roll {
    /// Locked until told otherwise, and so empty.
    pub fn new(now: Instant) -> Self {
        Self {
            photos: Vec::new(),
            locked: Some(now),
        }
    }

    pub fn locked(&self) -> bool {
        self.locked.is_some()
    }

    /// The phone locked: every photo so far is gone from the list. True if
    /// it was not locked before.
    pub fn lock(&mut self, now: Instant) -> bool {
        if self.locked() {
            return false;
        }
        self.locked = Some(now);
        self.photos.clear();
        true
    }

    /// The phone is unlocked: `all` the photos, and any saved since they
    /// were listed.
    pub fn unlock(&mut self, all: Vec<PathBuf>) {
        self.locked = None;
        let known = std::mem::replace(&mut self.photos, all);
        for photo in known {
            if !self.photos.contains(&photo) {
                self.photos.push(photo);
            }
        }
        crate::library::sort_media(&mut self.photos);
    }

    /// Takes in a photo whose shutter was released at `shot`; false if it is
    /// in the list already, or is from before the phone locked.
    pub fn saved(&mut self, photo: PathBuf, shot: Instant) -> bool {
        if self.locked.is_some_and(|locked| shot < locked) || self.photos.contains(&photo) {
            return false;
        }
        self.photos.insert(0, photo);
        true
    }

    pub fn remove(&mut self, index: usize) {
        self.photos.remove(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn photo(name: &str) -> PathBuf {
        PathBuf::from(format!("/photos/IMG_{name}.jpg"))
    }

    #[test]
    fn starts_with_nothing_until_the_phone_is_known_to_be_unlocked() {
        let now = Instant::now();
        let mut roll = Roll::new(now);
        assert!(roll.locked() && roll.is_empty());
        roll.unlock(vec![photo("2"), photo("1")]);
        assert!(!roll.locked());
        assert_eq!(*roll, [photo("2"), photo("1")]);
    }

    #[test]
    fn a_lock_leaves_only_what_is_taken_after_it() {
        let start = Instant::now();
        let mut roll = Roll::new(start);
        roll.unlock(vec![photo("1")]);
        let locked = start + Duration::from_secs(10);
        assert!(roll.lock(locked));
        assert!(roll.is_empty());

        // Developed after the lock, taken before it.
        assert!(!roll.saved(photo("2"), start + Duration::from_secs(9)));
        assert!(roll.is_empty());

        assert!(roll.saved(photo("3"), locked + Duration::from_secs(1)));
        assert!(roll.saved(photo("4"), locked + Duration::from_secs(2)));
        assert!(!roll.saved(photo("4"), locked + Duration::from_secs(2)));
        assert_eq!(*roll, [photo("4"), photo("3")]);

        // Hearing again that it is locked neither clears them nor moves the
        // moment on.
        assert!(!roll.lock(locked + Duration::from_secs(5)));
        assert_eq!(roll.len(), 2);
        assert!(roll.saved(photo("5"), locked + Duration::from_secs(3)));
    }

    #[test]
    fn an_unlock_brings_all_back_and_the_next_lock_hides_all_again() {
        let start = Instant::now();
        let mut roll = Roll::new(start);
        assert!(roll.saved(photo("3"), start + Duration::from_secs(1)));
        assert!(roll.saved(photo("4"), start + Duration::from_secs(2)));
        // Listed before the last one was saved.
        roll.unlock(vec![photo("3"), photo("2"), photo("1")]);
        assert_eq!(*roll, [photo("4"), photo("3"), photo("2"), photo("1")]);
        assert!(roll.lock(start + Duration::from_secs(3)));
        assert!(roll.is_empty());
    }

    #[test]
    fn unlock_interleaves_photos_and_videos_chronologically() {
        let start = Instant::now();
        let mut roll = Roll::new(start);
        let newer_photo = PathBuf::from("/photos/IMG_20261228_180500.jpg");
        let mid_video = PathBuf::from("/photos/VID_20261228_180300.mp4");
        let older_photo = PathBuf::from("/photos/IMG_20261228_180100.jpg");
        let oldest_video = PathBuf::from("/photos/VID_20261227_090000.mp4");
        assert!(roll.saved(newer_photo.clone(), start + Duration::from_secs(1)));
        roll.unlock(vec![
            mid_video.clone(),
            older_photo.clone(),
            oldest_video.clone(),
        ]);
        assert_eq!(*roll, [newer_photo, mid_video, older_photo, oldest_video]);
    }
}
