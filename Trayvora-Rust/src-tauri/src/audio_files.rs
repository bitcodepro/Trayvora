use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};
use tokio::sync::watch;

const SEGMENT_SECONDS: u32 = 120;
const PEAK_UPLOAD_SIZE: u32 = 24_000_000;

pub(crate) struct PreparedAudio {
    audio: PathBuf,
    reader: hound::WavReader<BufReader<File>>,
    max_samples: u32,
    consumed: u32,
    directory: tempfile::TempDir,
}

pub(crate) struct Clip {
    pub(crate) audio: PathBuf,
    pub(crate) offset_ms: u64,
    pub(crate) duration_ms: u64,
    _scratch: Option<tempfile::NamedTempFile>,
}

impl PreparedAudio {
    pub(crate) fn open(
        source: &Path,
        scratch: &Path,
        cancel: &watch::Receiver<bool>,
    ) -> Result<Self, String> {
        if !source.is_absolute() || !source.is_file() {
            return Err("Choose an existing absolute audio file.".into());
        }
        if *cancel.borrow() {
            return Err("Audio operation cancelled.".into());
        }
        let directory =
            tempfile::tempdir_in(scratch).map_err(|_| "Could not create an audio workspace.")?;
        let pcm = |path: &Path| -> Option<hound::WavReader<BufReader<File>>> {
            let reader = hound::WavReader::open(path).ok()?;
            let spec = reader.spec();
            (spec.sample_format == hound::SampleFormat::Int
                && spec.bits_per_sample == 16
                && spec.channels > 0
                && spec.sample_rate > 0)
                .then_some(reader)
        };
        let (audio, reader) = match pcm(source).filter(|_| {
            source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        }) {
            Some(reader) => (source.to_path_buf(), reader),
            None => {
                let normalized = directory.path().join("normalized.wav");
                crate::media_encoding::convert(
                    source,
                    &normalized,
                    crate::openai_audio::SpeechFormat::Wav,
                    cancel,
                )?;
                let reader =
                    pcm(&normalized).ok_or("Windows did not produce a usable PCM WAV file.")?;
                (normalized, reader)
            }
        };
        let spec = reader.spec();
        let channels = u32::from(spec.channels);
        let max_frames = (SEGMENT_SECONDS * spec.sample_rate.min(u32::MAX / SEGMENT_SECONDS))
            .min((PEAK_UPLOAD_SIZE - 4096) / 2 / channels);
        if reader.len() == 0 || reader.len() % channels != 0 || max_frames == 0 {
            return Err("The audio file has no complete PCM samples.".into());
        }
        let max_samples = max_frames * channels;
        Ok(Self {
            directory,
            audio,
            reader,
            max_samples,
            consumed: 0,
        })
    }

    pub(crate) fn next(&mut self, stop: &watch::Receiver<bool>) -> Result<Option<Clip>, String> {
        if *stop.borrow() {
            return Err("Audio operation cancelled.".into());
        }
        let total = self.reader.len();
        let pending = total.saturating_sub(self.consumed);
        if pending == 0 {
            return Ok(None);
        }
        let spec = self.reader.spec();
        let millis = |samples: u32| {
            u64::from(samples) * 1000 / u64::from(spec.channels) / u64::from(spec.sample_rate)
        };
        let take = pending.min(self.max_samples);
        let offset_ms = millis(self.consumed);
        let duration_ms = millis(self.consumed + take) - offset_ms;
        self.consumed += take;
        let source_fits = total <= self.max_samples
            && std::fs::metadata(&self.audio)
                .is_ok_and(|info| info.len() <= u64::from(PEAK_UPLOAD_SIZE));
        if source_fits {
            return Ok(Some(Clip {
                audio: self.audio.clone(),
                offset_ms,
                duration_ms,
                _scratch: None,
            }));
        }
        let mut part = tempfile::Builder::new()
            .prefix("segment-")
            .suffix(".wav")
            .tempfile_in(self.directory.path())
            .map_err(|_| "Could not save the audio segment.")?;
        {
            let mut output =
                hound::WavWriter::new(std::io::BufWriter::new(part.as_file_mut()), spec)
                    .map_err(|_| "Could not open the audio segment.")?;
            let mut samples = self.reader.samples::<i16>();
            for index in 0..take {
                if index % 65_536 == 0 && *stop.borrow() {
                    return Err("Audio operation cancelled.".into());
                }
                let sample = samples
                    .next()
                    .ok_or("The audio file ended early.")?
                    .map_err(|_| "The audio file contains invalid PCM samples.")?;
                output
                    .write_sample(sample)
                    .map_err(|_| "Could not save the audio segment.")?;
            }
            output
                .finalize()
                .map_err(|_| "Could not finish the audio segment.")?;
        }
        Ok(Some(Clip {
            audio: part.path().to_path_buf(),
            offset_ms,
            duration_ms,
            _scratch: Some(part),
        }))
    }
}

#[derive(Default)]
pub(crate) struct Captions {
    text: String,
    count: usize,
}
impl Captions {
    pub(crate) fn import(&mut self, srt: &str, offset: u64) -> Result<(), String> {
        let srt = srt.replace("\r\n", "\n");
        for block in srt
            .trim()
            .split("\n\n")
            .filter(|text| !text.trim().is_empty())
        {
            let mut lines = block.lines();
            lines
                .next()
                .and_then(|index| index.trim().parse::<u32>().ok())
                .ok_or("Invalid subtitle number.")?;
            let (start, end) = lines
                .next()
                .and_then(|line| line.split_once(" --> "))
                .ok_or("Invalid subtitle time range.")?;
            let timestamp = |text| {
                parse_timestamp(text)
                    .and_then(|time| time.checked_add(offset))
                    .ok_or("Invalid subtitle timestamp.")
            };
            let rendered = lines.collect::<Vec<_>>().join("\n");
            self.push(timestamp(start)?, timestamp(end)?, &rendered)?;
        }
        Ok(())
    }

    pub(crate) fn approximate(
        &mut self,
        text: &str,
        offset: u64,
        duration: u64,
    ) -> Result<(), String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        for word in text.split_whitespace() {
            if !line.is_empty() && line.chars().count() + word.chars().count() > 83 {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            lines.push(line);
        }
        let count = lines.len() as u64;
        for (index, line) in lines.into_iter().enumerate() {
            let index = index as u64;
            self.push(
                offset + duration * index / count,
                offset + duration * (index + 1) / count,
                &line,
            )?;
        }
        Ok(())
    }

    fn push(&mut self, start: u64, end: u64, line: &str) -> Result<(), String> {
        use std::fmt::Write;
        if end < start {
            return Err("Invalid subtitle time range.".into());
        }
        if line.trim().is_empty() {
            return Ok(());
        }
        if self.text.len() + line.len() + 80 > 1_048_576 {
            return Err("The subtitle output exceeds 1 MB.".into());
        }
        self.count += 1;
        let _ = writeln!(
            self.text,
            "{}\n{} --> {}\n{}\n",
            self.count,
            format_timestamp(start),
            format_timestamp(end),
            line
        );
        Ok(())
    }

    pub(crate) fn finish(self) -> String {
        self.text
    }
}

pub(crate) fn format_timestamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn parse_timestamp(value: &str) -> Option<u64> {
    let (clock, fraction) = value.split_once(',')?;
    let mut parts = clock.split(':');
    let h = parts.next()?.parse::<u64>().ok()?;
    let m = parts.next()?.parse::<u64>().ok()?;
    let s = parts.next()?.parse::<u64>().ok()?;
    let ms = fraction.parse::<u64>().ok()?;
    if m >= 60 || s >= 60 || fraction.len() != 3 || parts.next().is_some() {
        return None;
    }
    h.checked_mul(3_600_000)?
        .checked_add(m * 60_000 + s * 1000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stitches_timestamped_and_approximate_segments() {
        let mut output = Captions::default();
        output
            .import("1\r\n00:00:01,100 --> 00:00:02,200\r\nBonjour\r\n", 120_000)
            .unwrap();
        output.approximate("World", 240_000, 10_000).unwrap();
        assert_eq!(output.finish(), "1\n00:02:01,100 --> 00:02:02,200\nBonjour\n\n2\n00:04:00,000 --> 00:04:10,000\nWorld\n\n");
    }

    #[test]
    fn cuts_audio_on_complete_frames_and_keeps_the_timeline() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..64 {
            writer.write_sample(0_i16).unwrap();
        }
        writer.finalize().unwrap();
        let (_, stop) = watch::channel(false);
        let mut input = PreparedAudio::open(&path, root.path(), &stop).unwrap();
        input.max_samples = 32;
        let a = input.next(&stop).unwrap().unwrap();
        let b = input.next(&stop).unwrap().unwrap();
        assert_eq!((a.offset_ms, a.duration_ms), (0, 2));
        assert_eq!((b.offset_ms, b.duration_ms), (2, 2));
        assert_eq!(hound::WavReader::open(&a.audio).unwrap().len(), 32);
        assert!(input.next(&stop).unwrap().is_none());
    }
}
