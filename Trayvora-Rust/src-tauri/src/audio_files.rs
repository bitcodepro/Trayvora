use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};
use tokio::sync::watch;

const SEGMENT_SECONDS: u32 = 120;
const SEARCH_SECONDS: u32 = 15;
const PEAK_UPLOAD_SIZE: u32 = 24_000_000;

/// Reads PCM audio in pieces of about two minutes. Each piece ends at the quietest 100 ms window near
/// the boundary so words are not cut (C# AudioFileChunks), and no piece exceeds the upload limit.
pub(crate) struct PreparedAudio {
    audio: PathBuf,
    reader: hound::WavReader<BufReader<File>>,
    /// Frames: the preferred piece length, the search distance around it and the hard maximum.
    target: u32,
    search: u32,
    limit: u32,
    consumed: u32,
    read: u32,
    carry: Vec<i16>,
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
        Self::open_with(source, scratch, cancel, SEGMENT_SECONDS, SEARCH_SECONDS)
    }

    pub(crate) fn open_with(
        source: &Path,
        scratch: &Path,
        cancel: &watch::Receiver<bool>,
        target_seconds: u32,
        search_seconds: u32,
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
        let frames = |seconds: u32| seconds.saturating_mul(spec.sample_rate);
        let limit = frames(target_seconds.saturating_add(search_seconds))
            .min((PEAK_UPLOAD_SIZE - 4096) / 2 / channels);
        let target = frames(target_seconds).min(limit);
        let search = frames(search_seconds).min(target);
        if reader.len() == 0 || reader.len() % channels != 0 || limit == 0 {
            return Err("The audio file has no complete PCM samples.".into());
        }
        Ok(Self {
            directory,
            audio,
            reader,
            target,
            search,
            limit,
            consumed: 0,
            read: 0,
            carry: Vec::new(),
        })
    }

    pub(crate) fn next(&mut self, stop: &watch::Receiver<bool>) -> Result<Option<Clip>, String> {
        if *stop.borrow() {
            return Err("Audio operation cancelled.".into());
        }
        let total = self.reader.len();
        if total.saturating_sub(self.consumed) == 0 {
            return Ok(None);
        }
        let spec = self.reader.spec();
        let channels = u32::from(spec.channels);
        let millis = |samples: u32| {
            u64::from(samples) * 1000 / u64::from(spec.channels) / u64::from(spec.sample_rate)
        };
        let wanted = self.limit * channels;
        let source_fits = self.consumed == 0
            && total <= wanted
            && std::fs::metadata(&self.audio)
                .is_ok_and(|info| info.len() <= u64::from(PEAK_UPLOAD_SIZE));
        if source_fits {
            self.consumed = total;
            return Ok(Some(Clip {
                audio: self.audio.clone(),
                offset_ms: 0,
                duration_ms: millis(total),
                _scratch: None,
            }));
        }
        {
            let mut samples = self.reader.samples::<i16>();
            while (self.carry.len() as u32) < wanted && self.read < total {
                if self.read % 65_536 == 0 && *stop.borrow() {
                    return Err("Audio operation cancelled.".into());
                }
                let sample = samples
                    .next()
                    .ok_or("The audio file ended early.")?
                    .map_err(|_| "The audio file contains invalid PCM samples.")?;
                self.carry.push(sample);
                self.read += 1;
            }
        }
        let ended = self.read >= total;
        let frames = self.carry.len() / channels as usize;
        let split = if ended && frames <= self.limit as usize {
            frames
        } else {
            quietest_split(
                &self.carry,
                channels as usize,
                spec.sample_rate,
                (self.target - self.search) as usize,
                (self.target + self.search).min(self.limit) as usize,
            )
        };
        let take = split * channels as usize;
        let mut part = tempfile::Builder::new()
            .prefix("segment-")
            .suffix(".wav")
            .tempfile_in(self.directory.path())
            .map_err(|_| "Could not save the audio segment.")?;
        {
            let mut output =
                hound::WavWriter::new(std::io::BufWriter::new(part.as_file_mut()), spec)
                    .map_err(|_| "Could not open the audio segment.")?;
            for sample in self.carry.drain(..take) {
                output
                    .write_sample(sample)
                    .map_err(|_| "Could not save the audio segment.")?;
            }
            output
                .finalize()
                .map_err(|_| "Could not finish the audio segment.")?;
        }
        let offset_ms = millis(self.consumed);
        self.consumed += take as u32;
        Ok(Some(Clip {
            audio: part.path().to_path_buf(),
            offset_ms,
            duration_ms: millis(self.consumed) - offset_ms,
            _scratch: Some(part),
        }))
    }
}

/// Frame index in the middle of the quietest 100 ms window between frames `from` and `to`
/// (C# AudioFileChunks.QuietestSplit). Windows advance by 50 ms.
pub(crate) fn quietest_split(
    pcm: &[i16],
    channels: usize,
    rate: u32,
    from: usize,
    to: usize,
) -> usize {
    let channels = channels.max(1);
    let frames = pcm.len() / channels;
    let window = (rate as usize / 10).max(1);
    let step = (window / 2).max(1);
    let to = to.min(frames.saturating_sub(window));
    if to <= from {
        return frames.min(from.max(1));
    }
    let mut best = to;
    let mut best_energy = f64::MAX;
    let mut start = from;
    while start <= to {
        let energy = pcm[start * channels..(start + window) * channels]
            .iter()
            .map(|sample| f64::from(*sample) * f64::from(*sample))
            .sum::<f64>();
        if energy < best_energy {
            best_energy = energy;
            best = start + window / 2;
        }
        start += step;
    }
    best
}

/// Splits text into pieces of at most `limit` characters, preferring paragraph and sentence ends
/// (C# SpeechFiles.Split).
pub(crate) fn split_speech(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(2);
    let mut pieces = Vec::new();
    let mut rest: Vec<char> = text.trim().chars().collect();
    while rest.len() > limit {
        let window = &rest[..limit];
        let last = |test: &dyn Fn(usize) -> bool| (0..window.len()).rev().find(|&i| test(i));
        let paragraph = last(&|i| i + 1 < window.len() && window[i] == '\n' && window[i + 1] == '\n');
        let mut cut = paragraph.map_or(-1, |i| i as isize);
        if cut < (limit / 2) as isize {
            let sentence = last(&|i| matches!(window[i], '.' | '!' | '?' | '…' | '\n'));
            cut = cut.max(sentence.map_or(-1, |i| i as isize));
        }
        if cut < (limit / 2) as isize {
            cut = last(&|i| window[i] == ' ').map_or(-1, |i| i as isize);
        }
        let cut = if cut <= 0 { limit - 1 } else { cut as usize };
        let piece: String = rest[..=cut].iter().collect();
        pieces.push(piece.trim().to_owned());
        let remaining: String = rest[cut + 1..].iter().collect();
        rest = remaining.trim_start().chars().collect();
    }
    if !rest.is_empty() {
        pieces.push(rest.into_iter().collect());
    }
    pieces
}

/// The format and sample bytes of a PCM WAV file. Streamed WAV responses may declare an unknown data
/// length, so the data chunk is cut at the end of the file.
fn wav_parts(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("A speech part is not a WAV file.".into());
    }
    let mut format = None;
    let mut position = 12usize;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let size = u32::from_le_bytes(bytes[position + 4..position + 8].try_into().expect("4 bytes"))
            as usize;
        let body = position + 8;
        let end = body.saturating_add(size).min(bytes.len());
        if id == b"fmt " {
            format = Some(&bytes[body..end]);
        } else if id == b"data" {
            let format = format.ok_or("A speech part has no WAV format.")?;
            return Ok((format, &bytes[body..end]));
        }
        position = end.saturating_add(size & 1);
    }
    Err("A speech part has no audio data.".into())
}

/// Joins WAV clips with the same format into one WAV file (C# SpeechFiles.JoinWav).
pub(crate) fn join_wav(clips: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let mut format: Option<&[u8]> = None;
    let mut data = Vec::new();
    for clip in clips {
        let (clip_format, samples) = wav_parts(clip)?;
        if format.is_some_and(|known| known != clip_format) {
            return Err("Speech parts came back in different audio formats.".into());
        }
        if clip_format.len() < 16 {
            return Err("A speech part has an invalid WAV format.".into());
        }
        let align = usize::from(u16::from_le_bytes([clip_format[12], clip_format[13]])).max(1);
        format = Some(clip_format);
        data.extend_from_slice(&samples[..samples.len() / align * align]);
    }
    let format = format.ok_or("No audio was generated.")?;
    let data_len = u32::try_from(data.len()).map_err(|_| "The joined audio exceeds 4 GB.")?;
    let riff_len = 4 + 8 + format.len() + 8 + data.len() + (format.len() & 1);
    let riff_len = u32::try_from(riff_len).map_err(|_| "The joined audio exceeds 4 GB.")?;
    let mut output = Vec::with_capacity(riff_len as usize + 8);
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&riff_len.to_le_bytes());
    output.extend_from_slice(b"WAVE");
    output.extend_from_slice(b"fmt ");
    output.extend_from_slice(&(format.len() as u32).to_le_bytes());
    output.extend_from_slice(format);
    if format.len() & 1 == 1 {
        output.push(0);
    }
    output.extend_from_slice(b"data");
    output.extend_from_slice(&data_len.to_le_bytes());
    output.extend_from_slice(&data);
    Ok(output)
}

/// Splits a part's plain text into sentences, merged up to about `max_chars`, and shares the part's
/// time by text length (C# SubtitleFile.Spread). Returns (start, end, text) in milliseconds.
pub(crate) fn spread(
    text: &str,
    start: u64,
    duration: u64,
    max_chars: usize,
) -> Vec<(u64, u64, String)> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.trim().chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace()
            && index > 0
            && matches!(chars[index - 1], '.' | '!' | '?' | '…')
        {
            while index < chars.len() && chars[index].is_whitespace() {
                index += 1;
            }
            sentences.push(std::mem::take(&mut current));
            continue;
        }
        current.push(ch);
        index += 1;
    }
    sentences.push(current);
    let mut lines: Vec<String> = Vec::new();
    for sentence in sentences.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        match lines.last_mut() {
            Some(last) if last.chars().count() + 1 + sentence.chars().count() <= max_chars => {
                last.push(' ');
                last.push_str(sentence);
            }
            _ => lines.push(sentence.to_owned()),
        }
    }
    let total = lines.iter().map(|line| line.chars().count() as u64).sum::<u64>();
    let mut used = 0u64;
    let mut cues = Vec::with_capacity(lines.len());
    for line in lines {
        let from = start + duration * used / total.max(1);
        used += line.chars().count() as u64;
        let to = start + duration * used / total.max(1);
        cues.push((from, to, line));
    }
    cues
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
        for (start, end, line) in spread(text, offset, duration, 84) {
            self.push(start, end, &line)?;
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

    fn tone_with_gap(path: &Path, tone: f64, gap: f64, tail: f64) {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for (seconds, sound) in [(tone, true), (gap, false), (tail, true)] {
            for i in 0..(seconds * 44_100.0) as usize {
                let value = if sound {
                    ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 9000.0)
                        as i16
                } else {
                    0
                };
                writer.write_sample(value).unwrap();
                writer.write_sample(value).unwrap();
            }
        }
        writer.finalize().unwrap();
    }

    #[test]
    fn long_files_are_cut_at_the_quiet_moment_near_the_boundary() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("long.wav");
        tone_with_gap(&path, 18.0, 1.0, 11.0);
        let (_, stop) = watch::channel(false);
        let mut input = PreparedAudio::open_with(&path, root.path(), &stop, 20, 4).unwrap();
        let first = input.next(&stop).unwrap().unwrap();
        // Cut inside the silent gap, not at 20 s.
        assert!((18_000..=19_000).contains(&first.duration_ms), "{}", first.duration_ms);
        assert_eq!(first.offset_ms, 0);
        let mut total = first.duration_ms;
        let mut offset = first.duration_ms;
        while let Some(clip) = input.next(&stop).unwrap() {
            assert_eq!(clip.offset_ms, offset);
            offset += clip.duration_ms;
            total += clip.duration_ms;
        }
        assert!((29_980..=30_000).contains(&total), "{total}");
    }

    #[test]
    fn quietest_split_picks_the_middle_of_the_quietest_window() {
        let mut pcm = vec![8_000_i16; 16_000 * 3];
        for sample in &mut pcm[24_000..25_600] {
            *sample = 0;
        }
        let split = quietest_split(&pcm, 1, 16_000, 16_000, 32_000);
        assert!((24_000..25_600).contains(&split), "{split}");
        assert_eq!(quietest_split(&pcm, 1, 16_000, 40_000, 30_000), 40_000);
    }

    #[test]
    fn long_text_is_split_at_sentence_ends() {
        let text = "Это одно предложение для проверки. ".repeat(300);
        let pieces = split_speech(&text, 4000);
        assert!(pieces.len() >= 3);
        assert!(pieces.iter().all(|piece| piece.chars().count() <= 4000));
        assert!(pieces[..pieces.len() - 1].iter().all(|piece| piece.ends_with('.')));
        let squash = |value: &str| value.replace(' ', "");
        assert_eq!(squash(&text), squash(&pieces.concat()));
        assert_eq!(split_speech("  short  ", 4000), ["short"]);
        let words = split_speech(&"word ".repeat(30), 20);
        assert!(words.iter().all(|piece| piece.chars().count() <= 20));
        assert_eq!(split_speech(&"x".repeat(9), 4), ["xxxx", "xxxx", "x"]);
    }

    fn wav(seconds: f64, rate: u32) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for i in 0..(seconds * f64::from(rate)) as u32 {
            writer.write_sample((i % 100) as i16).unwrap();
        }
        writer.finalize().unwrap();
        cursor.into_inner()
    }

    #[test]
    fn generated_speech_parts_join_into_one_wav() {
        let joined = join_wav(&[wav(1.0, 24_000), wav(2.0, 24_000)]).unwrap();
        let reader = hound::WavReader::new(std::io::Cursor::new(&joined)).unwrap();
        assert_eq!(reader.duration(), 72_000);
        assert_eq!(reader.spec().sample_rate, 24_000);
        // A streamed response that declares an unknown data length is cut at the end of the file.
        let mut streamed = wav(1.0, 24_000);
        let data = streamed.windows(4).position(|w| w == b"data").unwrap();
        streamed[data + 4..data + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        let joined = join_wav(&[streamed, wav(1.0, 24_000)]).unwrap();
        assert_eq!(hound::WavReader::new(std::io::Cursor::new(&joined)).unwrap().duration(), 48_000);
        assert!(join_wav(&[wav(1.0, 24_000), wav(1.0, 16_000)]).is_err());
        assert!(join_wav(&[]).is_err());
        assert!(join_wav(&[b"not audio".to_vec()]).is_err());
    }

    #[test]
    fn spread_shares_part_time_by_sentence_and_keeps_offset() {
        let start = 120_000;
        let cues = spread("Aaaa. Bbbb.", start, 10_000, 5);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].0, start);
        assert_eq!(cues[0].1, cues[1].0);
        assert_eq!(cues[1].1, start + 10_000);
        assert_eq!(cues[1].2, "Bbbb.");
        assert_eq!(spread("One. Two.", start, 0, 84).len(), 1);
        assert!(spread("  ", start, 0, 84).is_empty());
        let uneven = spread("A. Bbbbbbbbb.", 0, 1_200, 3);
        assert_eq!((uneven[0].1, uneven[1].1), (200, 1_200));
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
        (input.target, input.search, input.limit) = (16, 0, 16);
        let a = input.next(&stop).unwrap().unwrap();
        let b = input.next(&stop).unwrap().unwrap();
        assert_eq!((a.offset_ms, a.duration_ms), (0, 2));
        assert_eq!((b.offset_ms, b.duration_ms), (2, 2));
        assert_eq!(hound::WavReader::open(&a.audio).unwrap().len(), 32);
        assert!(input.next(&stop).unwrap().is_none());
    }
}
