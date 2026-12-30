use super::{AudioLayout, CaptureSettings};
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::ffi::{CString, c_char, c_void};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[repr(C)]
struct Config {
    display: i32,
    fps: i32,
    bitrate: i32,
    peak: i32,
    sample_rate: i32,
    channels: i32,
    desktop_channels: i32,
    separate: i32,
    microphone: i32,
    reserved: i32,
}

type Open = unsafe extern "C" fn(*const Config, *const c_char, *mut *mut c_void, i32) -> i32;
type Frame = unsafe extern "C" fn(*mut c_void, *mut i64) -> i32;
type Audio = unsafe extern "C" fn(*mut c_void, *const f32, i32) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);

struct Encoder {
    handle: *mut c_void,
    frame: Frame,
    audio: Audio,
    close: Close,
}

fn check(result: i32, action: &str) -> Result<(), String> {
    if result < 0 {
        Err(format!("Internal recorder could not {action} ({result})."))
    } else {
        Ok(())
    }
}

impl Encoder {
    fn open(runtime: &Path, config: &Config, output: &Path, height: u32) -> Result<Self, String> {
        let path = CString::new(output.to_str().ok_or("Invalid capture folder.")?)
            .map_err(|e| e.to_string())?;
        static RUNTIME: OnceLock<Result<Library, String>> = OnceLock::new();
        let library = RUNTIME
            .get_or_init(|| {
                let runtime = runtime.canonicalize().map_err(|e| e.to_string())?;
                unsafe {
                    Library::load_with_flags(
                        runtime,
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                    )
                }
                .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let mut handle = std::ptr::null_mut();
        let (frame, audio, close) = unsafe {
            let open = library
                .get::<Open>(b"kidal_capture_open_v2\0")
                .map_err(|e| e.to_string())?;
            let frame = library
                .get::<Frame>(b"kidal_capture_frame_v1\0")
                .map_err(|e| e.to_string())?;
            let audio = library
                .get::<Audio>(b"kidal_capture_audio_v1\0")
                .map_err(|e| e.to_string())?;
            let close = library
                .get::<Close>(b"kidal_capture_close_v1\0")
                .map_err(|e| e.to_string())?;
            check(
                open(config, path.as_ptr(), &mut handle, height as i32),
                "open the encoder",
            )?;
            (*frame, *audio, *close)
        };
        if handle.is_null() {
            return Err("Internal recorder did not start.".into());
        }
        Ok(Self {
            handle,
            frame,
            audio,
            close,
        })
    }

    fn next_frame(&self) -> Result<Duration, String> {
        let mut elapsed = 0;
        check(
            unsafe { (self.frame)(self.handle, &mut elapsed) },
            "encode video",
        )?;
        Ok(Duration::from_micros(elapsed.max(0) as u64))
    }

    fn write_audio(&self, samples: &[f32]) -> Result<(), String> {
        check(
            unsafe { (self.audio)(self.handle, samples.as_ptr(), samples.len() as i32) },
            "encode audio",
        )
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { (self.close)(self.handle) };
    }
}

pub(super) struct AudioSink {
    samples: mpsc::SyncSender<Vec<f32>>,
    recycled: mpsc::Receiver<Vec<f32>>,
}

impl Write for AudioSink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        if !data.len().is_multiple_of(4) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut block = self.recycled.try_recv().unwrap_or_default();
        block.clear();
        block.extend(
            data.as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| f32::from_le_bytes(*bytes)),
        );
        self.samples.try_send(block).map_err(|e| match e {
            mpsc::TrySendError::Full(_) => io::Error::other("Audio fell behind the video."),
            mpsc::TrySendError::Disconnected(_) => io::Error::from(io::ErrorKind::BrokenPipe),
        })?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) struct Session {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Session {
    pub(super) fn start(
        runtime: &Path,
        directory: &Path,
        settings: &CaptureSettings,
        layout: AudioLayout,
    ) -> Result<(Self, AudioSink, Instant), String> {
        let config = Config {
            display: settings.display_index as i32,
            fps: settings.fps as i32,
            bitrate: settings.bitrate_mbps as i32,
            peak: settings.peak_bitrate() as i32,
            sample_rate: layout.rate as i32,
            channels: layout.channels() as i32,
            desktop_channels: layout.desktop_channels as i32,
            separate: layout.separate.into(),
            microphone: layout.microphone.into(),
            reserved: 0,
        };
        let height = settings.height;
        let runtime = runtime.to_owned();
        let output = directory.join("segment-%09d.ts");
        let (ready, first_frame) = mpsc::sync_channel(1);
        let (samples, blocks) = mpsc::sync_channel::<Vec<f32>>(100);
        let (recycle, recycled) = mpsc::sync_channel(12);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::Builder::new()
            .name("kidal-nvenc".into())
            .spawn(move || {
                let encoder = Encoder::open(&runtime, &config, &output, height)?;
                let elapsed = encoder.next_frame()?;
                let origin = Instant::now()
                    .checked_sub(elapsed)
                    .ok_or("Invalid capture clock.")?;
                if ready.send(origin).is_err() {
                    return Ok(());
                }
                drop(ready);
                while !stopping.load(Ordering::Acquire) {
                    for block in blocks.try_iter().take(8) {
                        encoder.write_audio(&block)?;
                        let _ = recycle.try_send(block);
                    }
                    encoder.next_frame()?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let mut session = Self {
            stop,
            worker: Some(worker),
        };
        let started_at = match first_frame.recv_timeout(Duration::from_secs(8)) {
            Ok(time) => time,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(session.exit_error()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err("Internal recorder took too long to start.".into());
            }
        };
        Ok((session, AudioSink { samples, recycled }, started_at))
    }

    fn exit_error(&mut self) -> String {
        match self.worker.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => e,
            _ => "The internal recorder stopped unexpectedly.".to_owned(),
        }
    }

    pub(super) fn check(&mut self) -> Result<(), String> {
        if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            Err(self.exit_error())
        } else {
            Ok(())
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}
