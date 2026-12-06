use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
};

pub struct Recorder {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<Result<PathBuf, String>>>,
}

impl Recorder {
    pub fn start(output: PathBuf) -> Result<Self, String> {
        if !output.is_absolute() || output.extension().and_then(|v| v.to_str()) != Some("wav") {
            return Err("Recording requires an absolute WAV output path".into());
        }
        if output.exists() {
            return Err("Recording output already exists".into());
        }
        let parent = output
            .parent()
            .ok_or("Recording output has no parent directory")?;
        if !parent.is_dir() {
            return Err("Recording directory does not exist".into());
        }
        let (stop_tx, stop_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let result = capture(output, stop_rx, &ready_tx);
            if let Err(error) = &result {
                let _ = ready_tx.send(Err(error.clone()));
            }
            result
        });
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                stop: Some(stop_tx),
                worker: Some(worker),
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                let _ = worker.join();
                Err("Recording worker stopped during initialization".into())
            }
        }
    }

    pub fn stop(mut self) -> Result<PathBuf, String> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.worker
            .take()
            .ok_or("Recording has already stopped")?
            .join()
            .map_err(|_| "Recording worker panicked".to_string())?
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            if let Ok(Ok(path)) = worker.join() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

struct Capture {
    writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    channels: usize,
    rate: u32,
    phase: u32,
    error: Option<String>,
}

impl Capture {
    fn write<T: cpal::Sample>(&mut self, data: &[T])
    where
        f32: cpal::FromSample<T>,
    {
        for frame in data.chunks_exact(self.channels) {
            let mono = frame
                .iter()
                .map(|sample| sample.to_sample::<f32>())
                .sum::<f32>()
                / self.channels as f32;
            self.phase += 16_000;
            while self.phase >= self.rate {
                self.phase -= self.rate;
                let value = (mono.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                if let Err(error) = self.writer.write_sample(value) {
                    self.error.get_or_insert_with(|| error.to_string());
                    return;
                }
            }
        }
    }
}

fn stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    capture: Arc<Mutex<Capture>>,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let failure = Arc::clone(&capture);
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                if let Ok(mut state) = capture.lock() {
                    state.write(data);
                }
            },
            move |error| {
                if let Ok(mut state) = failure.lock() {
                    state.error = Some(error.to_string());
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

struct TemporaryWave(Option<PathBuf>);

impl Drop for TemporaryWave {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn capture(
    output: PathBuf,
    stop: mpsc::Receiver<()>,
    ready: &mpsc::SyncSender<Result<(), String>>,
) -> Result<PathBuf, String> {
    #[cfg(not(windows))]
    return Err("System audio capture requires Windows WASAPI".into());
    // CPAL enables AUDCLNT_STREAMFLAGS_LOOPBACK when an eRender device is opened as input.
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No default system audio is available")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config: cpal::StreamConfig = supported.clone().into();
    if config.channels == 0 || config.sample_rate.0 == 0 {
        return Err("Invalid system audio configuration".into());
    }
    // CreateNew prevents replacing a file created between start validation and worker initialization.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)
        .map_err(|e| e.to_string())?;
    let mut temporary = TemporaryWave(Some(output.clone()));
    let writer = hound::WavWriter::new(
        std::io::BufWriter::new(file),
        hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .map_err(|e| e.to_string())?;
    let state = Arc::new(Mutex::new(Capture {
        writer,
        channels: config.channels as usize,
        rate: config.sample_rate.0,
        phase: 0,
        error: None,
    }));
    let input = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&device, &config, Arc::clone(&state)),
        cpal::SampleFormat::I16 => stream::<i16>(&device, &config, Arc::clone(&state)),
        cpal::SampleFormat::U16 => stream::<u16>(&device, &config, Arc::clone(&state)),
        format => Err(format!(
            "System audio sample format {format:?} is not supported"
        )),
    }?;
    input.play().map_err(|e| e.to_string())?;
    let _ = ready.send(Ok(()));
    let _ = stop.recv();
    drop(input);
    let state = Arc::try_unwrap(state)
        .map_err(|_| "Recording callback is still active".to_string())?
        .into_inner()
        .map_err(|e| e.to_string())?;
    state.writer.finalize().map_err(|e| e.to_string())?;
    if let Some(error) = state.error {
        return Err(format!("System audio capture failed: {error}"));
    }
    temporary.0 = None;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recorder_can_be_kept_in_shared_application_state() {
        fn assert_send<T: Send>() {}
        assert_send::<Recorder>();
    }
    #[test]
    fn relative_output_is_rejected_before_accessing_system_audio() {
        assert!(Recorder::start(PathBuf::from("recording.wav")).is_err());
    }
}
