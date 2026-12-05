//! Playing animated previews (key previews from the daemon, and the GIF trim
//! prompt's suggested loop) in the GUI.

use std::time::Duration;

use iced::widget::image::Handle;

/// A looping animation: frames with how long each stays up.
#[derive(Debug, Clone)]
pub struct Anim {
    frames: Vec<(Handle, Duration)>,
    total: Duration,
}

impl Anim {
    /// `None` unless there are at least two frames and some running time.
    pub fn new(frames: Vec<(Handle, Duration)>) -> Option<Anim> {
        let total = frames.iter().map(|f| f.1).sum::<Duration>();
        (frames.len() > 1 && !total.is_zero()).then_some(Anim { frames, total })
    }

    /// The frame showing `elapsed` into playback (looping).
    pub fn frame(&self, elapsed: Duration) -> &Handle {
        let delays: Vec<Duration> = self.frames.iter().map(|f| f.1).collect();
        &self.frames[frame_index(&delays, self.total, elapsed)].0
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn total(&self) -> Duration {
        self.total
    }

    pub fn first(&self) -> &Handle {
        &self.frames[0].0
    }

    pub fn last(&self) -> &Handle {
        &self.frames[self.frames.len() - 1].0
    }
}

/// Which frame is up `elapsed` into a loop of `delays` (summing to `total`).
pub fn frame_index(delays: &[Duration], total: Duration, elapsed: Duration) -> usize {
    if total.is_zero() || delays.is_empty() {
        return 0;
    }
    let mut t = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
    for (i, d) in delays.iter().enumerate() {
        if t < *d {
            return i;
        }
        t -= *d;
    }
    delays.len() - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_index_follows_delays_and_loops() {
        let ms = Duration::from_millis;
        let d = [ms(100), ms(50), ms(150)];
        let total = ms(300);
        assert_eq!(frame_index(&d, total, ms(0)), 0);
        assert_eq!(frame_index(&d, total, ms(99)), 0);
        assert_eq!(frame_index(&d, total, ms(100)), 1);
        assert_eq!(frame_index(&d, total, ms(160)), 2);
        assert_eq!(frame_index(&d, total, ms(299)), 2);
        assert_eq!(frame_index(&d, total, ms(300)), 0, "wraps");
        assert_eq!(
            frame_index(&d, total, ms(1_020)),
            1,
            "120 ms into the 4th loop"
        );
    }

    #[test]
    fn a_single_frame_is_not_an_animation() {
        let h = Handle::from_rgba(1, 1, vec![0, 0, 0, 255]);
        assert!(Anim::new(vec![(h.clone(), Duration::from_millis(50))]).is_none());
        assert!(Anim::new(vec![(h.clone(), Duration::ZERO), (h, Duration::ZERO)]).is_none());
    }
}
