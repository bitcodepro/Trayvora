use crate::capture::{Level, Pipeline, TARGET_RATE};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
};

pub struct Recorder {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<Result<PathBuf, String>>>,
    level: Arc<Level>,
}

impl Recorder {
    /// Records every active output device at once (calls often play through a headset that is not the
    /// default device) and keeps the loudest recording (C# WasapiRecorder.RecordOutputAsync).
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
            Ok(Ok(level)) => Ok(Self {
                stop: Some(stop_tx),
                worker: Some(worker),
                level,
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

    pub fn level(&self) -> Arc<Level> {
        self.level.clone()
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
    writer: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
    pipeline: Pipeline,
    error: Option<String>,
}

impl Capture {
    fn write<T: cpal::Sample>(&mut self, data: &[T])
    where
        f32: cpal::FromSample<T>,
    {
        let Some(writer) = self.writer.as_mut().filter(|_| self.error.is_none()) else {
            return;
        };
        if let Err(error) = self
            .pipeline
            .push(data, |value| writer.write_sample(value).map_err(|e| e.to_string()))
        {
            self.error = Some(error);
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
                    state.error.get_or_insert_with(|| error.to_string());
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

struct DeviceCapture {
    state: Arc<Mutex<Capture>>,
    stream: Option<cpal::Stream>,
    file: TemporaryWave,
}

fn open_device(
    device: &cpal::Device,
    path: PathBuf,
    level: Arc<Level>,
    index: usize,
) -> Result<DeviceCapture, String> {
    // CPAL enables AUDCLNT_STREAMFLAGS_LOOPBACK when an eRender device is opened as input.
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config: cpal::StreamConfig = supported.clone().into();
    if config.channels == 0 || config.sample_rate.0 == 0 {
        return Err("Invalid system audio configuration".into());
    }
    // CreateNew prevents replacing a file created between start validation and worker initialization.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    let guard = TemporaryWave(Some(path));
    let writer = hound::WavWriter::new(
        std::io::BufWriter::new(file),
        hound::WavSpec {
            channels: 1,
            sample_rate: TARGET_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .map_err(|e| e.to_string())?;
    let state = Arc::new(Mutex::new(Capture {
        writer: Some(writer),
        pipeline: Pipeline::new(config.channels as usize, config.sample_rate.0, level, index),
        error: None,
    }));
    let input = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(device, &config, Arc::clone(&state)),
        cpal::SampleFormat::I16 => stream::<i16>(device, &config, Arc::clone(&state)),
        cpal::SampleFormat::U16 => stream::<u16>(device, &config, Arc::clone(&state)),
        format => Err(format!(
            "System audio sample format {format:?} is not supported"
        )),
    }?;
    input.play().map_err(|e| e.to_string())?;
    Ok(DeviceCapture {
        state,
        stream: Some(input),
        file: guard,
    })
}

impl DeviceCapture {
    /// Stops the stream and finishes the WAV; returns the recorded sound energy.
    fn finish(&mut self) -> Result<f64, String> {
        drop(self.stream.take());
        let mut state = self.state.lock().map_err(|e| e.to_string())?;
        let writer = state.writer.take().ok_or("System audio capture already finished.")?;
        writer.finalize().map_err(|e| e.to_string())?;
        if let Some(error) = state.error.take() {
            return Err(format!("System audio capture failed: {error}"));
        }
        Ok(state.pipeline.energy())
    }
}

fn capture(
    output: PathBuf,
    stop: mpsc::Receiver<()>,
    ready: &mpsc::SyncSender<Result<Arc<Level>, String>>,
) -> Result<PathBuf, String> {
    #[cfg(not(windows))]
    return Err("System audio capture requires Windows WASAPI".into());
    let host = cpal::default_host();
    let mut devices = host
        .output_devices()
        .map(|list| list.collect::<Vec<_>>())
        .unwrap_or_default();
    if devices.is_empty() {
        devices.extend(host.default_output_device());
    }
    if devices.is_empty() {
        return Err("No system audio output is available".into());
    }
    let stem = output
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or("Invalid recording name")?
        .to_owned();
    let level = Level::new(devices.len());
    let mut opened = Vec::new();
    let mut failures = Vec::new();
    for (index, device) in devices.iter().enumerate() {
        let path = output.with_file_name(format!("{stem}.device-{index}.wav"));
        match open_device(device, path, level.clone(), index) {
            Ok(capture) => opened.push(capture),
            Err(error) => failures.push(error),
        }
    }
    if opened.is_empty() {
        return Err(failures
            .into_iter()
            .next()
            .unwrap_or_else(|| "No system audio output is available".into()));
    }
    let _ = ready.send(Ok(level));
    let _ = stop.recv();
    // Every device stops before any file is finalized, so they cover the same period.
    for capture in &mut opened {
        drop(capture.stream.take());
    }
    let results = opened.iter_mut().map(DeviceCapture::finish).collect::<Vec<_>>();
    let best = crate::capture::loudest(&results)?;
    let winner = opened[best].file.0.take().ok_or("Recording file is missing")?;
    if let Err(error) = std::fs::rename(&winner, &output) {
        let _ = std::fs::remove_file(&winner);
        return Err(error.to_string());
    }
    // Remaining TemporaryWave guards remove the other devices' recordings.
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
