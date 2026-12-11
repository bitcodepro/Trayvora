//! Shared capture pipeline for the microphone and system sound: mono mix, anti-alias low-pass,
//! 16 kHz resampling, live level tracking and loudest-device selection.
use std::sync::{
    atomic::{AtomicU32, AtomicU64, Ordering},
    Arc,
};

pub(crate) const TARGET_RATE: u32 = 16_000;
/// Peak below this level means nothing worth sending to a recognizer (C# WhisperTranscriber).
pub(crate) const SILENCE_PEAK: f32 = 0.002;

/// Live recording level shared with the UI. Each device has its own slot; the meter shows the loudest.
pub(crate) struct Level {
    slots: Vec<AtomicU32>,
    loudest: AtomicU32,
    samples: AtomicU64,
}

impl Level {
    pub(crate) fn new(devices: usize) -> Arc<Self> {
        Arc::new(Self {
            slots: (0..devices.max(1)).map(|_| AtomicU32::new(0)).collect(),
            loudest: AtomicU32::new(0),
            samples: AtomicU64::new(0),
        })
    }

    pub(crate) fn report(&self, device: usize, peak: f32) {
        let peak = if peak.is_finite() { peak.clamp(0.0, 1.0) } else { 0.0 };
        if let Some(slot) = self.slots.get(device) {
            slot.store(peak.to_bits(), Ordering::Relaxed);
        }
        let mut old = self.loudest.load(Ordering::Relaxed);
        while peak > f32::from_bits(old) {
            match self.loudest.compare_exchange_weak(
                old,
                peak.to_bits(),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => old = current,
            }
        }
    }

    /// Output samples of the longest device stream, for the elapsed time.
    pub(crate) fn advance(&self, total_samples: u64) {
        self.samples.fetch_max(total_samples, Ordering::Relaxed);
    }

    pub(crate) fn current(&self) -> f32 {
        self.slots
            .iter()
            .map(|slot| f32::from_bits(slot.load(Ordering::Relaxed)))
            .fold(0.0, f32::max)
    }

    pub(crate) fn loudest(&self) -> f32 {
        f32::from_bits(self.loudest.load(Ordering::Relaxed))
    }

    pub(crate) fn seconds(&self) -> f64 {
        self.samples.load(Ordering::Relaxed) as f64 / f64::from(TARGET_RATE)
    }
}

/// RBJ biquad low-pass section (direct form I).
#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    fn low_pass(rate: f64, cutoff: f64, q: f64) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * cutoff / rate;
        let alpha = w0.sin() / (2.0 * q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - cos) / 2.0 / a0,
            b1: (1.0 - cos) / a0,
            b2: (1.0 - cos) / 2.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Converts one channel of audio at any rate to 16 kHz. Rates above 16 kHz first pass a fourth-order
/// Butterworth low-pass at 7 kHz so content above the new Nyquist frequency does not fold back as noise.
pub(crate) struct Resampler {
    filters: Option<[Biquad; 2]>,
    step: f64,
    next: f64,
    index: u64,
    previous: f64,
}

impl Resampler {
    pub(crate) fn new(input_rate: u32) -> Self {
        let rate = f64::from(input_rate.max(1));
        let filters = (input_rate > TARGET_RATE).then(|| {
            let cutoff = (f64::from(TARGET_RATE) * 0.4375).min(rate * 0.45);
            [
                Biquad::low_pass(rate, cutoff, 0.541_196_1),
                Biquad::low_pass(rate, cutoff, 1.306_563),
            ]
        });
        Self {
            filters,
            step: rate / f64::from(TARGET_RATE),
            next: 0.0,
            index: 0,
            previous: 0.0,
        }
    }

    /// Feeds one input sample and emits the 16 kHz samples that become available.
    pub(crate) fn push(&mut self, sample: f32, mut emit: impl FnMut(f32)) {
        let mut value = f64::from(sample);
        if let Some(filters) = self.filters.as_mut() {
            for filter in filters {
                value = filter.process(value);
            }
        }
        let position = self.index as f64;
        let previous = if self.index == 0 { value } else { self.previous };
        while self.next <= position {
            let t = 1.0 - (position - self.next);
            emit((previous + (value - previous) * t) as f32);
            self.next += self.step;
        }
        self.previous = value;
        self.index += 1;
    }
}

pub(crate) fn to_pcm(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

/// One device stream: mono mix, resampling, level and energy bookkeeping around a PCM sink.
pub(crate) struct Pipeline {
    channels: usize,
    resampler: Resampler,
    level: Arc<Level>,
    device: usize,
    written: u64,
    energy: f64,
}

impl Pipeline {
    pub(crate) fn new(channels: usize, rate: u32, level: Arc<Level>, device: usize) -> Self {
        Self {
            channels: channels.max(1),
            resampler: Resampler::new(rate),
            level,
            device,
            written: 0,
            energy: 0.0,
        }
    }

    /// Sum of squared 16-bit samples written so far; the loudest device wins.
    pub(crate) fn energy(&self) -> f64 {
        self.energy
    }

    pub(crate) fn push<T: cpal::Sample>(
        &mut self,
        data: &[T],
        mut write: impl FnMut(i16) -> Result<(), String>,
    ) -> Result<(), String>
    where
        f32: cpal::FromSample<T>,
    {
        let mut peak = 0.0_f32;
        let mut failure = None;
        for frame in data.chunks_exact(self.channels) {
            let mono = frame
                .iter()
                .map(|sample| sample.to_sample::<f32>())
                .sum::<f32>()
                / self.channels as f32;
            peak = peak.max(mono.abs());
            let (written, energy) = (&mut self.written, &mut self.energy);
            self.resampler.push(mono, |value| {
                if failure.is_some() {
                    return;
                }
                let pcm = to_pcm(value);
                *energy += f64::from(pcm) * f64::from(pcm);
                match write(pcm) {
                    Ok(()) => *written += 1,
                    Err(error) => failure = Some(error),
                }
            });
            if failure.is_some() {
                break;
            }
        }
        self.level.report(self.device, peak);
        self.level.advance(self.written);
        failure.map_or(Ok(()), Err)
    }
}

/// Index of the loudest successful recording. Failed devices never win; when every device failed the
/// first failure is returned (C# WasapiRecorder.RecordLoudestAsync).
pub(crate) fn loudest(results: &[Result<f64, String>]) -> Result<usize, String> {
    let mut best: Option<(usize, f64)> = None;
    for (index, result) in results.iter().enumerate() {
        if let Ok(energy) = result {
            if best.is_none_or(|(_, top)| *energy > top) {
                best = Some((index, *energy));
            }
        }
    }
    match best {
        Some((index, _)) => Ok(index),
        None => Err(results
            .iter()
            .find_map(|result| result.as_ref().err().cloned())
            .unwrap_or_else(|| "No system audio device is available.".into())),
    }
}

/// The absolute peak of a 16-bit PCM WAV file, used to skip recognition of silent recordings.
pub(crate) fn wav_peak(path: &std::path::Path) -> Result<f32, String> {
    let mut reader = hound::WavReader::open(path).map_err(|_| "The recording is unreadable.")?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
        return Err("The recording is not 16-bit PCM.".into());
    }
    let mut peak = 0_i32;
    for sample in reader.samples::<i16>() {
        let sample = sample.map_err(|_| "The recording contains invalid samples.")?;
        peak = peak.max(i32::from(sample).abs());
    }
    Ok(peak as f32 / 32768.0)
}

pub(crate) fn is_silent(peak: f32) -> bool {
    peak < SILENCE_PEAK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, frequency: f64, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .map(|i| (0.5 * (2.0 * std::f64::consts::PI * frequency * i as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    fn resample(rate: u32, input: &[f32]) -> Vec<f32> {
        let mut resampler = Resampler::new(rate);
        let mut output = Vec::new();
        for sample in input {
            resampler.push(*sample, |value| output.push(value));
        }
        output
    }

    fn rms(samples: &[f32]) -> f64 {
        let tail = &samples[samples.len() / 4..];
        (tail.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / tail.len() as f64).sqrt()
    }

    #[test]
    fn resampling_keeps_duration_and_speech_band_level() {
        for rate in [44_100, 48_000, 96_000, 16_000, 8_000] {
            let output = resample(rate, &tone(rate, 440.0, 1.0));
            assert!((output.len() as i64 - 16_000).abs() <= 2, "{rate}: {}", output.len());
            let level = rms(&output);
            assert!((level - 0.3536).abs() < 0.03, "{rate}: {level}");
        }
    }

    #[test]
    fn content_above_the_new_nyquist_frequency_is_filtered_instead_of_aliased() {
        // A 15 kHz tone would fold back to 1 kHz with plain decimation from 48 kHz.
        let output = resample(48_000, &tone(48_000, 15_000.0, 1.0));
        assert!(rms(&output) < 0.02, "{}", rms(&output));
    }

    #[test]
    fn loudest_successful_device_wins_and_failures_never_win() {
        assert_eq!(loudest(&[Ok(1.0), Ok(9.0), Ok(3.0)]).unwrap(), 1);
        assert_eq!(
            loudest(&[Err("first".into()), Ok(0.0), Err("third".into())]).unwrap(),
            1
        );
        assert_eq!(loudest(&[Ok(5.0), Ok(5.0)]).unwrap(), 0);
        assert_eq!(
            loudest(&[Err("first".into()), Err("second".into())]).unwrap_err(),
            "first"
        );
        assert!(loudest(&[]).is_err());
    }

    #[test]
    fn level_reports_the_loudest_device_and_the_recording_maximum() {
        let level = Level::new(2);
        level.report(0, 0.25);
        level.report(1, 0.5);
        level.report(1, 0.1);
        assert_eq!(level.current(), 0.25);
        assert_eq!(level.loudest(), 0.5);
        level.advance(32_000);
        level.advance(16_000);
        assert_eq!(level.seconds(), 2.0);
    }

    #[test]
    fn pipeline_mixes_channels_and_tracks_energy() {
        let level = Level::new(1);
        let mut pipeline = Pipeline::new(2, 16_000, level.clone(), 0);
        let mut written = Vec::new();
        pipeline
            .push(&[0.5_f32, -0.5, 0.25, 0.25], |value| {
                written.push(value);
                Ok(())
            })
            .unwrap();
        assert_eq!(written, [0, to_pcm(0.25)]);
        assert_eq!(pipeline.energy(), f64::from(to_pcm(0.25)).powi(2));
        assert_eq!(level.loudest(), 0.25);
    }

    #[test]
    fn silent_wav_is_detected_without_a_recognizer() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("quiet.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..1600 {
            writer.write_sample(if i % 2 == 0 { 30_i16 } else { -30 }).unwrap();
        }
        writer.finalize().unwrap();
        let peak = wav_peak(&path).unwrap();
        assert!(is_silent(peak));
        assert!(!is_silent(0.01));
    }
}
