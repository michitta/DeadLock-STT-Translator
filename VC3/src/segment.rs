use crate::{
    bridge::now_ms,
    microphone::{FRAME_MS, Frame},
};

const ONSET_FRAMES: usize = 160 / FRAME_MS;
const END_SILENCE: usize = 320 / FRAME_MS;
const MIN_VOICE: usize = 120 / FRAME_MS;
const MAX_FRAMES: usize = 5000 / FRAME_MS;

#[derive(Debug, Default)]
pub struct Destination {
    pub version: u64,
    pub stamp: Option<u64>,
    pub channel: String,
}

pub struct Phrase {
    pub samples: Vec<i16>,
    pub destination: Destination,
    pub ended: u64,
}

#[derive(Default)]
pub struct Segmenter {
    pub level: i32,
    onset: std::collections::VecDeque<Frame>,
    samples: Vec<i16>,
    destination: Destination,
    voiced: usize,
    quiet: usize,
    wait: usize,
}

impl Segmenter {
    pub fn wait_for_silence(&mut self) {
        *self = Self {
            wait: END_SILENCE,
            ..Self::default()
        };
    }

    pub fn feed(
        &mut self,
        frame: Frame,
        threshold: i32,
        capture: impl FnOnce() -> Destination,
    ) -> Option<Phrase> {
        let energy: i64 = frame.iter().map(|sample| i64::from(*sample).pow(2)).sum();
        self.level = (energy / frame.len() as i64).isqrt() as i32;
        let speaking = self.level >= threshold;
        if self.wait != 0 {
            self.wait = if speaking { END_SILENCE } else { self.wait - 1 };
            return None;
        }
        if self.voiced == 0 {
            if !speaking {
                if self.onset.len() == ONSET_FRAMES {
                    self.onset.pop_front();
                }
                self.onset.push_back(frame);
                return None;
            }
            self.destination = capture();
            self.samples
                .reserve((MAX_FRAMES + ONSET_FRAMES) * frame.len());
            self.samples
                .resize((ONSET_FRAMES - self.onset.len()) * frame.len(), 0);
            for previous in self.onset.drain(..) {
                self.samples.extend_from_slice(&previous);
            }
        }
        self.samples.extend_from_slice(&frame);
        self.voiced += usize::from(speaking);
        self.quiet = if speaking { 0 } else { self.quiet + 1 };
        if self.quiet < END_SILENCE
            && self.samples.len() < (MAX_FRAMES + ONSET_FRAMES) * frame.len()
        {
            return None;
        }
        let finished = std::mem::take(self);
        (finished.voiced >= MIN_VOICE).then(|| Phrase {
            samples: finished.samples,
            destination: finished.destination,
            ended: now_ms(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SILENT: Frame = [0; crate::microphone::FRAME_SAMPLES];
    const LOUD: Frame = [i16::MIN; crate::microphone::FRAME_SAMPLES];

    #[test]
    fn binds_to_phrase_start_and_keeps_onset() {
        let mut detector = Segmenter::default();
        for _ in 0..10 {
            assert!(detector.feed(SILENT, 350, || unreachable!()).is_none());
        }
        let mut captures = 0;
        let mut result = None;
        for frame in [LOUD; MIN_VOICE].into_iter().chain([SILENT; END_SILENCE]) {
            result = detector.feed(frame, 350, || {
                captures += 1;
                Destination {
                    version: 3,
                    stamp: Some(11),
                    channel: "TEAM".to_owned(),
                }
            });
        }
        let phrase = result.unwrap();
        assert_eq!(captures, 1);
        assert_eq!(phrase.destination.stamp, Some(11));
        assert_eq!(
            phrase.samples.len(),
            (ONSET_FRAMES + MIN_VOICE + END_SILENCE) * LOUD.len()
        );
    }

    #[test]
    fn discards_clicks_and_partial_speech_on_switch() {
        let mut detector = Segmenter::default();
        for frame in [LOUD; MIN_VOICE - 1]
            .into_iter()
            .chain([SILENT; END_SILENCE])
            .chain([LOUD; MIN_VOICE])
        {
            assert!(detector.feed(frame, 350, Destination::default).is_none());
        }
        detector.wait_for_silence();
        for frame in [LOUD; MAX_FRAMES].into_iter().chain([SILENT; END_SILENCE]) {
            assert!(detector.feed(frame, 350, || unreachable!()).is_none());
        }
        for _ in 1..MAX_FRAMES {
            assert!(detector.feed(LOUD, 350, Destination::default).is_none());
        }
        assert!(detector.feed(LOUD, 350, Destination::default).is_some());
    }
}
