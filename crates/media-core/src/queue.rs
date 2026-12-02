//! The play queue: videos and streams to play next, each once, in order.

use crate::Video;
use serde::{Deserialize, Serialize};

/// Videos to play next, oldest first, each once (by `Video::video_id`). Saved as a plain list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Queue(Vec<Video>);

/// [`Queue::add`] found the video already queued; the queue is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlreadyQueued;

impl Queue {
    /// Adds `video` at the end, once. `Ok` with how many are queued now.
    pub fn add(&mut self, video: Video) -> Result<usize, AlreadyQueued> {
        if self.contains(&video.video_id) {
            return Err(AlreadyQueued);
        }
        self.0.push(video);
        Ok(self.0.len())
    }

    pub fn contains(&self, video_id: &str) -> bool {
        self.0.iter().any(|v| v.video_id == video_id)
    }

    /// Takes the first video out, if any.
    pub fn pop_front(&mut self) -> Option<Video> {
        (!self.0.is_empty()).then(|| self.0.remove(0))
    }

    /// Takes `video_id` out, if queued.
    pub fn take(&mut self, video_id: &str) -> Option<Video> {
        let i = self.0.iter().position(|v| v.video_id == video_id)?;
        Some(self.0.remove(i))
    }

    pub fn remove(&mut self, video_id: &str) {
        self.0.retain(|v| v.video_id != video_id);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn first(&self) -> Option<&Video> {
        self.0.first()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Video> {
        self.0.iter()
    }

    pub fn as_slice(&self) -> &[Video] {
        &self.0
    }
}

/// Each video once, in order (a repeat is skipped).
impl FromIterator<Video> for Queue {
    fn from_iter<I: IntoIterator<Item = Video>>(videos: I) -> Self {
        let mut q = Queue::default();
        for v in videos {
            // A repeat stays where it was first.
            if q.add(v).is_err() {
                continue;
            }
        }
        q
    }
}

impl From<Vec<Video>> for Queue {
    fn from(videos: Vec<Video>) -> Self {
        videos.into_iter().collect()
    }
}

impl<'a> IntoIterator for &'a Queue {
    type Item = &'a Video;
    type IntoIter = std::slice::Iter<'a, Video>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str) -> Video {
        Video {
            video_id: id.into(),
            title: id.into(),
            author: String::new(),
            duration: String::new(),
            thumbnail_url: None,
            metadata: String::new(),
            channel_id: None,
            channel_avatar: None,
            platform: Default::default(),
        }
    }

    #[test]
    fn each_video_is_queued_once_and_comes_out_in_order() {
        let mut q = Queue::default();
        assert_eq!(q.add(video("a")), Ok(1));
        assert_eq!(q.add(video("b")), Ok(2));
        assert_eq!(q.add(video("a")), Err(AlreadyQueued));
        assert_eq!(q.take("b").map(|v| v.video_id), Some("b".into()));
        assert_eq!(q.take("b"), None);
        assert_eq!(q.pop_front().map(|v| v.video_id), Some("a".into()));
        assert_eq!(q.pop_front(), None);
    }

    #[test]
    fn a_saved_queue_is_a_plain_list() {
        let mut q = Queue::default();
        q.add(video("a")).ok();
        let json = serde_json::to_value(&q).unwrap();
        assert!(json.is_array());
        assert_eq!(serde_json::from_value::<Queue>(json).unwrap(), q);
    }
}
