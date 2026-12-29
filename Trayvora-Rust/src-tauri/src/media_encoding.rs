use crate::openai_audio::SpeechFormat;
use std::{path::Path, time::Duration};
use tokio::sync::watch;

#[cfg(windows)]
pub(crate) fn convert(
    source: &Path,
    target: &Path,
    format: SpeechFormat,
    stop: &watch::Receiver<bool>,
) -> Result<(), String> {
    use windows::{
        core::HSTRING,
        Media::{
            MediaProperties::{
                AudioEncodingProperties, AudioEncodingQuality, MediaEncodingProfile,
            },
            Transcoding::MediaTranscoder,
        },
        Storage::StorageFile,
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }

    if *stop.borrow() {
        return Err("Audio operation cancelled.".into());
    }
    std::fs::File::create(target).map_err(|e| e.to_string())?;
    let conversion = (|| -> windows::core::Result<bool> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        let _apartment = Apartment;
        let source =
            StorageFile::GetFileFromPathAsync(&HSTRING::from(source.as_os_str()))?.join()?;
        let target =
            StorageFile::GetFileFromPathAsync(&HSTRING::from(target.as_os_str()))?.join()?;
        let profile = match format {
            SpeechFormat::Mp3 => MediaEncodingProfile::CreateMp3(AudioEncodingQuality::Medium)?,
            SpeechFormat::Wav => {
                let profile = MediaEncodingProfile::CreateWav(AudioEncodingQuality::Low)?;
                let pcm = AudioEncodingProperties::CreatePcm(16_000, 1, 16)?;
                profile.SetAudio(&pcm)?;
                profile
            }
        };
        let operation = MediaTranscoder::new()?
            .PrepareFileTranscodeAsync(&source, &target, &profile)?
            .join()?;
        if !operation.CanTranscode()? || *stop.borrow() {
            return Ok(false);
        }
        let encoding = operation.TranscodeAsync()?;
        while encoding.Status()? == windows_future::AsyncStatus::Started {
            if *stop.borrow() {
                encoding.Cancel()?;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        encoding.join()?;
        Ok(true)
    })();
    if *stop.borrow() {
        return Err("Audio operation cancelled.".into());
    }
    conversion.ok().filter(|completed| *completed).map(|_| ()).ok_or_else(|| match format {
        SpeechFormat::Mp3 => "Windows could not encode MP3 audio. WAV export is available.".into(),
        SpeechFormat::Wav => "Windows could not decode this file. Choose a supported audio file or convert it to PCM WAV.".into(),
    })
}

#[cfg(not(windows))]
pub(crate) fn convert(
    _source: &Path,
    _target: &Path,
    _format: SpeechFormat,
    _stop: &watch::Receiver<bool>,
) -> Result<(), String> {
    Err("Audio format conversion requires Windows.".into())
}
