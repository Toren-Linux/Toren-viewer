//! What a sound file looks like: its waveform, and the bars that move with it.

use std::collections::HashMap;
use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::media;

const RATE: usize = 22_050;
/// Sound is decoded in parts of this many seconds, about 4 MB each.
const PART: usize = 100;
const WINDOW: usize = 2048;

fn samples(path: &Path, from: usize, seconds: usize, rate: usize) -> Vec<f32> {
    let (from, seconds, rate) = (from.to_string(), seconds.to_string(), rate.to_string());
    let after = ["-map", "0:a:0", "-ac", "1", "-ar", &rate, "-f", "s16le", "-"];
    let raw = media::run("ffmpeg", &["-ss", &from, "-t", &seconds], path, &after).unwrap_or_default();
    raw.as_chunks().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect()
}

/// The loudest point in each of `n` equal parts, from 0 to 1. Read in the background.
pub fn waveform(path: &Path, seconds: f64, n: usize) -> Receiver<Vec<f32>> {
    let (send, receive) = channel();
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        // enough detail for a drawing, at a rate that keeps hours of sound small
        let all = samples(&path, 0, seconds.ceil().min(6.0 * 3600.0) as usize + 1, 2000);
        let step = (all.len() / n).max(1);
        let peaks: Vec<f32> = all.chunks(step).take(n).map(|c| c.iter().fold(0.0, |a, v| v.abs().max(a))).collect();
        let top = peaks.iter().copied().fold(0.01, f32::max);
        let _ = send.send(peaks.iter().map(|p| p / top).collect());
    });
    receive
}

/// The strength of low to high notes at any moment of a file.
pub struct Spectrum {
    path: PathBuf,
    parts: HashMap<usize, Option<Vec<f32>>>,
    send: Sender<(usize, Vec<f32>)>,
    receive: Receiver<(usize, Vec<f32>)>,
}

impl Spectrum {
    pub fn new(path: &Path) -> Self {
        let (send, receive) = channel();
        Self { path: path.to_path_buf(), parts: HashMap::new(), send, receive }
    }

    fn need(&mut self, part: usize) {
        if self.parts.contains_key(&part) {
            return;
        }
        self.parts.insert(part, None);
        let (path, send) = (self.path.clone(), self.send.clone());
        std::thread::spawn(move || {
            let _ = send.send((part, samples(&path, part * PART, PART, RATE)));
        });
    }

    pub fn bars(&mut self, at: f64, n: usize) -> Vec<f32> {
        for (part, sound) in self.receive.try_iter() {
            self.parts.insert(part, Some(sound));
        }
        let at = at.max(0.0);
        let part = at as usize / PART;
        self.need(part);
        if at as usize % PART > PART - 15 {
            self.need(part + 1);
        }
        self.parts.retain(|p, _| *p == part || *p == part + 1);
        let start = ((at - (part * PART) as f64) * RATE as f64) as usize;
        match self.parts.get(&part) {
            Some(Some(sound)) if start < sound.len() => bands(&sound[start..], n),
            _ => vec![0.0; n],
        }
    }
}

fn bands(sound: &[f32], n: usize) -> Vec<f32> {
    let mut re = vec![0.0; WINDOW];
    let mut im = vec![0.0; WINDOW];
    for (i, v) in sound.iter().take(WINDOW).enumerate() {
        re[i] = v * (0.5 - 0.5 * (2.0 * PI * i as f32 / WINDOW as f32).cos());
    }
    fft(&mut re, &mut im);
    // each bar covers the same musical distance
    let (low, high) = (45.0f32, 10_000.0f32);
    let bin = |k: usize| low * (high / low).powf(k as f32 / n as f32) * WINDOW as f32 / RATE as f32;
    (0..n)
        .map(|k| {
            let from = bin(k) as usize;
            let to = (bin(k + 1).ceil() as usize).clamp(from + 1, WINDOW / 2);
            let power = (from..to).map(|i| re[i] * re[i] + im[i] * im[i]).fold(0.0, f32::max);
            let loud = 10.0 * (power / (WINDOW * WINDOW / 16) as f32).max(1e-12).log10();
            // music gets quieter towards the high notes; lift them so that all bars move
            ((loud + 62.0 + 14.0 * k as f32 / n as f32) / 62.0).clamp(0.0, 1.0)
        })
        .collect()
}

/// In place, for a length that is a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= n {
        let half = size / 2;
        for k in 0..half {
            let (s, c) = (-2.0 * PI * k as f32 / size as f32).sin_cos();
            for a in (k..n).step_by(size) {
                let b = a + half;
                let (x, y) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        size *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pure_tone_lifts_its_own_bar_most() {
        let tone = |hz: f32| (0..WINDOW).map(|i| (2.0 * PI * hz * i as f32 / RATE as f32).sin()).collect::<Vec<_>>();
        let top = |b: Vec<f32>| (0..b.len()).max_by(|x, y| b[*x].total_cmp(&b[*y])).unwrap();
        let (low, high) = (top(bands(&tone(200.0), 40)), top(bands(&tone(4000.0), 40)));
        assert!((9..=12).contains(&low), "200 Hz is in bar {low}");
        assert!((31..=34).contains(&high), "4000 Hz is in bar {high}");
        assert!(bands(&vec![0.0; WINDOW], 40).iter().all(|b| *b == 0.0));
    }
}
