use crate::capture::{Level, Pipeline, TARGET_RATE};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneDevice {
    /// Stable Windows endpoint ID. Older settings that stored a device name still resolve by name.
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// An active audio endpoint in the same order CPAL enumerates it (eAll, then filtered by direction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub id: String,
    pub name: String,
}

#[cfg(windows)]
pub(crate) fn endpoints(capture: bool) -> Result<(Vec<Endpoint>, Option<String>), String> {
    use windows::{
        core::Interface,
        Win32::{
            Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
            Foundation::RPC_E_CHANGED_MODE,
            Media::Audio::{
                eAll, eCapture, eConsole, eRender, IMMDeviceEnumerator, IMMEndpoint,
                MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
            },
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                StructuredStorage::PropVariantToStringAlloc, CLSCTX_ALL,
                COINIT_APARTMENTTHREADED, STGM_READ,
            },
        },
    };
    fn take(text: windows::core::PWSTR) -> String {
        let value = unsafe { text.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(text.0 as *const _)) };
        value
    }
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if initialized.is_err() && initialized != RPC_E_CHANGED_MODE {
        return Err("Windows audio devices are unavailable.".into());
    }
    let wanted = if capture { eCapture } else { eRender };
    let result = (|| -> windows::core::Result<(Vec<Endpoint>, Option<String>)> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let collection = enumerator.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
            let mut list = Vec::new();
            for index in 0..collection.GetCount()? {
                let device = collection.Item(index)?;
                if device.cast::<IMMEndpoint>()?.GetDataFlow()? != wanted {
                    continue;
                }
                let id = take(device.GetId()?);
                let value = device
                    .OpenPropertyStore(STGM_READ)?
                    .GetValue(&PKEY_Device_FriendlyName)?;
                let name = take(PropVariantToStringAlloc(&value)?);
                list.push(Endpoint { id, name });
            }
            let default = enumerator
                .GetDefaultAudioEndpoint(wanted, eConsole)
                .and_then(|device| device.GetId())
                .ok()
                .map(take);
            Ok((list, default))
        }
    })();
    if initialized.is_ok() {
        unsafe { CoUninitialize() };
    }
    result.map_err(|_| "Could not list Windows audio devices.".into())
}

#[cfg(not(windows))]
pub(crate) fn endpoints(_capture: bool) -> Result<(Vec<Endpoint>, Option<String>), String> {
    Err("Audio endpoint IDs require Windows.".into())
}

/// Enumerates devices only. Does not open a recording stream.
pub fn devices() -> Result<Vec<MicrophoneDevice>, String> {
    let host = cpal::default_host();
    let mut devices = match endpoints(true) {
        Ok((list, default)) => list
            .into_iter()
            .map(|endpoint| MicrophoneDevice {
                is_default: default.as_deref() == Some(endpoint.id.as_str()),
                id: endpoint.id,
                name: endpoint.name,
            })
            .collect::<Vec<_>>(),
        Err(_) => {
            let default = host.default_input_device().and_then(|d| d.name().ok());
            host.input_devices()
                .map_err(|e| format!("Could not list microphones: {e}"))?
                .filter_map(|d| d.name().ok())
                .map(|name| MicrophoneDevice {
                    is_default: default.as_deref() == Some(name.as_str()),
                    id: name.clone(),
                    name,
                })
                .collect()
        }
    };
    devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(devices)
}

/// Resolves a saved microphone (endpoint ID, or a device name saved by older versions) to the index of
/// the CPAL input device. An ID never falls back to another device with a different name.
pub(crate) fn resolve_index(
    endpoints: &[Endpoint],
    names: &[String],
    selection: &str,
) -> Result<usize, String> {
    if let Some(position) = endpoints.iter().position(|e| e.id == selection) {
        let name = &endpoints[position].name;
        if names.get(position) == Some(name) {
            return Ok(position);
        }
        return named_index(names, name);
    }
    if selection.starts_with("{0.0.") {
        return Err(
            "The selected microphone is unavailable. Choose another device or Windows default."
                .into(),
        );
    }
    named_index(names, selection)
}
fn validate_name(name: Option<&str>) -> Result<Option<String>, String> {
    let name = name.map(str::trim).filter(|s| !s.is_empty());
    if name.is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control)) {
        return Err("Invalid microphone device name.".into());
    }
    Ok(name.map(str::to_owned))
}
fn named_index(names: &[String], name: &str) -> Result<usize, String> {
    let indices = names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.as_str() == name)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    match indices.as_slice(){[index]=>Ok(*index),[]=>Err("The selected microphone is unavailable. Choose another device or Windows default.".into()),_=>Err("More than one microphone has this name. Choose Windows default or rename the device in Windows.".into())}
}

pub struct Recorder {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<Result<PathBuf, String>>>,
    level: Arc<Level>,
}

impl Recorder {
    pub fn start(output: PathBuf) -> Result<Self, String> {
        Self::start_named(output, None)
    }
    pub fn start_named(output: PathBuf, microphone: Option<&str>) -> Result<Self, String> {
        let microphone = validate_name(microphone)?;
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
        let abandoned = Arc::new(AtomicBool::new(false));
        let abandoned_worker = abandoned.clone();
        let level = Level::new(1);
        let worker_level = level.clone();
        let worker = thread::spawn(move || {
            let result = capture(
                output,
                microphone.as_deref(),
                stop_rx,
                &ready_tx,
                worker_level,
            );
            if abandoned_worker.load(Ordering::SeqCst) {
                if let Ok(path) = &result {
                    let _ = std::fs::remove_file(path);
                }
                return Err("Recording startup was cancelled.".into());
            }
            if let Err(error) = &result {
                let _ = ready_tx.send(Err(error.clone()));
            }
            result
        });
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(Self {
                stop: Some(stop_tx),
                worker: Some(worker),
                level,
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                abandoned.store(true, Ordering::SeqCst);
                drop(ready_rx);
                let _ = stop_tx.send(());
                // Do not block the caller on a stuck audio driver. Dropping the ready receiver
                // makes a late initializer abandon its stream and remove its temporary WAV.
                drop(worker);
                Err("Microphone initialization timed out or stopped.".into())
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
    writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    pipeline: Pipeline,
    error: Option<String>,
}

impl Capture {
    fn write<T: cpal::Sample>(&mut self, data: &[T])
    where
        f32: cpal::FromSample<T>,
    {
        if self.error.is_some() {
            return;
        }
        let writer = &mut self.writer;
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
    microphone: Option<&str>,
    stop: mpsc::Receiver<()>,
    ready: &mpsc::SyncSender<Result<(), String>>,
    level: Arc<Level>,
) -> Result<PathBuf, String> {
    let host = cpal::default_host();
    let device = if let Some(selection) = microphone {
        let mut devices = host
            .input_devices()
            .map_err(|e| e.to_string())?
            .map(|d| (d.name().unwrap_or_default(), d))
            .collect::<Vec<_>>();
        let names = devices.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        let listed = endpoints(true).map(|(list, _)| list).unwrap_or_default();
        let index = resolve_index(&listed, &names, selection)?;
        devices.remove(index).1
    } else {
        host.default_input_device()
            .ok_or("No default microphone is available")?
    };
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config: cpal::StreamConfig = supported.clone().into();
    if config.channels == 0 || config.sample_rate.0 == 0 {
        return Err("Invalid microphone configuration".into());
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
            sample_rate: TARGET_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .map_err(|e| e.to_string())?;
    let state = Arc::new(Mutex::new(Capture {
        writer,
        pipeline: Pipeline::new(config.channels as usize, config.sample_rate.0, level, 0),
        error: None,
    }));
    let input = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&device, &config, Arc::clone(&state)),
        cpal::SampleFormat::I16 => stream::<i16>(&device, &config, Arc::clone(&state)),
        cpal::SampleFormat::U16 => stream::<u16>(&device, &config, Arc::clone(&state)),
        format => Err(format!(
            "Microphone sample format {format:?} is not supported"
        )),
    }?;
    input.play().map_err(|e| e.to_string())?;
    if ready.send(Ok(())).is_err() {
        drop(input);
        return Err("Recording startup was cancelled.".into());
    }
    let _ = stop.recv();
    drop(input);
    let state = Arc::try_unwrap(state)
        .map_err(|_| "Recording callback is still active".to_string())?
        .into_inner()
        .map_err(|e| e.to_string())?;
    state.writer.finalize().map_err(|e| e.to_string())?;
    if let Some(error) = state.error {
        return Err(format!("Microphone capture failed: {error}"));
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
    fn relative_output_is_rejected_before_accessing_microphone() {
        assert!(Recorder::start(PathBuf::from("recording.wav")).is_err());
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    #[test]
    fn exact_named_selection_never_falls_back() {
        let names = vec!["A".into(), "B".into(), "B".into()];
        assert_eq!(named_index(&names, "A").unwrap(), 0);
        assert!(named_index(&names, "B").is_err());
        assert!(named_index(&names, "missing").is_err());
    }
    #[test]
    fn saved_endpoint_id_selects_that_device_even_with_duplicate_names() {
        let endpoints = vec![
            Endpoint { id: "{0.0.1.00000000}.{a}".into(), name: "USB".into() },
            Endpoint { id: "{0.0.1.00000000}.{b}".into(), name: "USB".into() },
            Endpoint { id: "{0.0.1.00000000}.{c}".into(), name: "Array".into() },
        ];
        let names = vec!["USB".to_string(), "USB".into(), "Array".into()];
        assert_eq!(resolve_index(&endpoints, &names, "{0.0.1.00000000}.{b}").unwrap(), 1);
        assert_eq!(resolve_index(&endpoints, &names, "{0.0.1.00000000}.{c}").unwrap(), 2);
        // A removed device never falls back to another microphone.
        assert!(resolve_index(&endpoints, &names, "{0.0.1.00000000}.{gone}").is_err());
        // Names saved by older versions still resolve when unique.
        assert_eq!(resolve_index(&endpoints, &names, "Array").unwrap(), 2);
        assert!(resolve_index(&endpoints, &names, "USB").is_err());
        // Different enumeration order falls back to the endpoint's unique name.
        let reordered = vec!["Array".to_string(), "USB".into()];
        assert_eq!(resolve_index(&endpoints, &reordered, "{0.0.1.00000000}.{c}").unwrap(), 0);
    }
    #[test]
    fn invalid_names_fail_before_microphone_access() {
        assert!(Recorder::start_named(PathBuf::from("relative.wav"), Some("bad\nname")).is_err());
        assert!(validate_name(Some(&"x".repeat(513))).is_err());
        assert_eq!(validate_name(Some(" ")).unwrap(), None);
    }
    #[test]
    fn temporary_wave_is_removed_without_capture() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("capture.wav");
        std::fs::write(&path, b"partial").unwrap();
        {
            let _guard = TemporaryWave(Some(path.clone()));
        }
        assert!(!path.exists());
    }
}
