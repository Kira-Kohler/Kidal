use std::mem::ManuallyDrop;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{BLOB, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, Interface, Ref, implement};

pub(crate) const SAMPLE_RATE: u32 = 48_000;
pub(crate) const TICKS_PER_SECOND: u64 = 10_000_000;

pub struct ProcessAudio {
    stop: Arc<AtomicBool>,
    errors: mpsc::Receiver<String>,
    worker: Option<JoinHandle<()>>,
}

impl ProcessAudio {
    pub fn take_error(&self) -> Option<String> {
        match self.errors.try_recv() {
            Ok(message) => Some(message),
            Err(mpsc::TryRecvError::Disconnected) if !self.stop.load(Ordering::Acquire) => {
                Some("The audio capture thread stopped unexpectedly.".to_owned())
            }
            _ => None,
        }
    }
}

impl Drop for ProcessAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn qpc_100ns() -> u64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0;
        unsafe { QueryPerformanceFrequency(&mut frequency) }.expect("QueryPerformanceFrequency");
        frequency
    });
    let mut counter = 0;
    unsafe { QueryPerformanceCounter(&mut counter) }.expect("QueryPerformanceCounter");
    ((counter as u128 * TICKS_PER_SECOND as u128) / frequency as u128) as u64
}

pub fn start(
    pid: u32,
    exclude: bool,
    on_packet: impl FnMut(u64, &[f32]) + Send + 'static,
) -> Result<ProcessAudio, String> {
    if pid == 0 {
        return Err("Choose a valid process to capture its audio.".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (error_tx, errors) = mpsc::channel();
    let worker = thread::Builder::new()
        .name(format!("audio-{pid}"))
        .spawn(move || {
            let stream = match Loopback::open(pid, exclude) {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            if ready_tx.send(Ok(())).is_ok()
                && let Err(error) = stream.capture(&worker_stop, on_packet)
            {
                let _ = error_tx.send(format!(
                    "Audio capture for process {pid} was interrupted: {error}"
                ));
            }
        })
        .map_err(|error| format!("Could not start audio capture for process {pid}: {error}"))?;
    match ready_rx.recv_timeout(Duration::from_secs(6)) {
        Ok(Ok(())) => Ok(ProcessAudio {
            stop,
            errors,
            worker: Some(worker),
        }),
        Ok(Err(error)) => Err(error),
        Err(_) => {
            stop.store(true, Ordering::Release);
            Err(format!(
                "Windows did not respond when starting audio capture for process {pid}."
            ))
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activation {
    complete: SyncSender<()>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for Activation_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.complete.try_send(());
        Ok(())
    }
}

fn activate(pid: u32, exclude: bool) -> Result<IAudioClient, String> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: if exclude {
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                } else {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                },
            },
        },
    };
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    let payload = unsafe { &mut *variant.Anonymous.Anonymous };
    payload.vt = VT_BLOB;
    payload.Anonymous.blob = BLOB {
        cbSize: size_of_val(&params) as u32,
        pBlobData: std::ptr::from_mut(&mut params).cast(),
    };
    let (complete, wait) = mpsc::sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = Activation { complete }.into();
    let activation_error = |error| {
        format!(
            "Could not isolate audio for process {pid}. This feature requires Windows 10 build 20348 or later, or Windows 11. {error}"
        )
    };
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )
    }
    .map_err(activation_error)?;
    wait.recv_timeout(Duration::from_secs(4)).map_err(|_| {
        format!("Windows timed out while starting audio capture for process {pid}.")
    })?;
    let mut result = HRESULT::default();
    let mut interface = None;
    unsafe { operation.GetActivateResult(&mut result, &mut interface) }
        .map_err(activation_error)?;
    result.ok().map_err(activation_error)?;
    interface
        .ok_or_else(|| format!("Process {pid} has no audio interface."))?
        .cast()
        .map_err(activation_error)
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Loopback {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    event: OwnedHandle,
    _apartment: Apartment,
}

impl Loopback {
    fn open(pid: u32, exclude: bool) -> Result<Self, String> {
        let audio_error =
            |error| format!("Could not set up audio capture for process {pid}: {error}");
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(audio_error)?;
        let apartment = Apartment;
        let event = unsafe {
            OwnedHandle::from_raw_handle(
                CreateEventW(None, false, false, None)
                    .map_err(audio_error)?
                    .0,
            )
        };
        let client = activate(pid, exclude)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, None) }
            .map_err(audio_error)?;
        unsafe { client.SetEventHandle(HANDLE(event.as_raw_handle())) }.map_err(audio_error)?;
        let capture = unsafe { client.GetService::<IAudioCaptureClient>() }.map_err(audio_error)?;
        unsafe { client.Start() }.map_err(audio_error)?;
        Ok(Self {
            capture,
            client,
            event,
            _apartment: apartment,
        })
    }

    fn capture(
        &self,
        stop: &AtomicBool,
        mut on_packet: impl FnMut(u64, &[f32]),
    ) -> Result<(), String> {
        let event = HANDLE(self.event.as_raw_handle());
        let mut samples = Vec::new();
        while !stop.load(Ordering::Acquire) {
            match unsafe { WaitForSingleObject(event, 50) } {
                WAIT_TIMEOUT => continue,
                WAIT_OBJECT_0 => {}
                _ => return Err(windows::core::Error::from_thread().to_string()),
            }
            while !stop.load(Ordering::Acquire)
                && unsafe { self.capture.GetNextPacketSize() }.map_err(|error| error.to_string())?
                    > 0
            {
                let Some(timestamp) = self
                    .packet(&mut samples)
                    .map_err(|error| error.to_string())?
                else {
                    break;
                };
                if !samples.is_empty() {
                    on_packet(timestamp, &samples);
                }
            }
        }
        Ok(())
    }

    fn packet(&self, samples: &mut Vec<f32>) -> windows::core::Result<Option<u64>> {
        let mut data = std::ptr::null_mut();
        let mut frames = 0;
        let mut flags = 0;
        let mut timestamp = 0;
        unsafe {
            self.capture.GetBuffer(
                &mut data,
                &mut frames,
                &mut flags,
                None,
                Some(&mut timestamp),
            )?
        };
        if frames == 0 {
            return Ok(None);
        }
        if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
            samples.clear();
        } else {
            samples.resize(frames as usize * 2, 0.0);
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data,
                    samples.as_mut_ptr().cast(),
                    size_of_val(samples.as_slice()),
                );
            }
        }
        unsafe { self.capture.ReleaseBuffer(frames)? };
        if timestamp == 0 || flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 {
            timestamp = qpc_100ns()
                .saturating_sub(u64::from(frames) * TICKS_PER_SECOND / u64::from(SAMPLE_RATE));
        }
        Ok(Some(timestamp))
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}
