use crate::library;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, UNIX_EPOCH};

pub(crate) const MAX_TRACK_GAIN: f32 = 4.0;
const MIX_KNEE: f32 = 0.85;
const MIX_HEADROOM: f32 = 0.10;

pub(crate) fn valid_track_gains(gains: &[f32]) -> bool {
    gains
        .iter()
        .all(|gain| (0.0..=MAX_TRACK_GAIN).contains(gain))
}

pub(crate) fn limit_boosted_sample(sample: f32) -> f32 {
    let excess = sample.abs() - MIX_KNEE;
    if excess > 0.0 {
        (MIX_KNEE + MIX_HEADROOM * (excess / MIX_HEADROOM).tanh()).copysign(sample)
    } else {
        sample
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
struct AudioMixIdentity {
    path: PathBuf,
    size: u64,
    modified_seconds: u64,
    modified_nanoseconds: u32,
}

#[derive(Serialize, Deserialize)]
struct SavedAudioMix {
    version: u8,
    source: AudioMixIdentity,
    tracks: Vec<String>,
    stream_indices: Vec<u32>,
    gains: Vec<f32>,
}

fn audio_mix_identity(input: &Path) -> Result<AudioMixIdentity, String> {
    let path = input
        .canonicalize()
        .map_err(|_| "Could not identify this clip to save its audio mix.".to_owned())?;
    let metadata = path
        .metadata()
        .map_err(|_| "Could not read this clip to save its audio mix.".to_owned())?;
    if !metadata.is_file() {
        return Err("Choose a video file to save its audio mix.".into());
    }
    let modified = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .ok_or_else(|| "Could not verify when this clip was last modified.".to_owned())?;
    Ok(AudioMixIdentity {
        path,
        size: metadata.len(),
        modified_seconds: modified.as_secs(),
        modified_nanoseconds: modified.subsec_nanos(),
    })
}

fn audio_mix_path(directory: &Path, identity: &AudioMixIdentity) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    identity.hash(&mut hasher);
    directory.join(format!("{:016x}.json", hasher.finish()))
}

fn valid_audio_mix(probe: &library::ClipProbe, gains: &[f32]) -> bool {
    !probe.audio_tracks.is_empty()
        && probe.audio_tracks.len() == gains.len()
        && probe.audio_stream_indices.len() == gains.len()
        && valid_track_gains(gains)
}

pub(crate) fn load_audio_mix(
    input: &Path,
    probe: &library::ClipProbe,
) -> Result<Option<Vec<f32>>, String> {
    read_audio_mix(&library::app_data_dir().join("audio-mixes"), input, probe)
}

pub(crate) fn saved_mix_revision(input: &Path) -> Result<Option<u64>, String> {
    read_mix_revision(&library::app_data_dir().join("audio-mixes"), input)
}

fn read_mix_revision(directory: &Path, input: &Path) -> Result<Option<u64>, String> {
    let identity = audio_mix_identity(input)?;
    let path = audio_mix_path(directory, &identity);
    let Some(bytes) = audio_mix_bytes(&path)? else {
        return Ok(None);
    };
    let saved: SavedAudioMix = serde_json::from_slice(&bytes).map_err(|_| {
        "The audio mix saved for this clip is invalid. Save a new mix to replace it.".to_owned()
    })?;
    if saved.version != 1 || saved.source != identity {
        return Ok(None);
    }
    if saved.gains.is_empty()
        || saved.tracks.len() != saved.gains.len()
        || saved.stream_indices.len() != saved.gains.len()
        || !valid_track_gains(&saved.gains)
    {
        return Err(
            "The audio mix saved for this clip is invalid. Save a new mix to replace it.".into(),
        );
    }
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(Some(hasher.finish()))
}

pub(crate) fn render_saved_mix(
    input: &Path,
    output_directory: &Path,
) -> Result<Option<PathBuf>, String> {
    let probe = library::probe_clip(input)?;
    let Some(gains) = load_audio_mix(input, &probe)? else {
        return Ok(None);
    };
    export_selection(
        input,
        output_directory,
        0.0,
        probe.duration_seconds,
        &probe,
        &gains,
    )
    .map(Some)
}

fn read_audio_mix(
    directory: &Path,
    input: &Path,
    probe: &library::ClipProbe,
) -> Result<Option<Vec<f32>>, String> {
    let identity = audio_mix_identity(input)?;
    let path = audio_mix_path(directory, &identity);
    let Some(bytes) = audio_mix_bytes(&path)? else {
        return Ok(None);
    };
    let saved: SavedAudioMix = serde_json::from_slice(&bytes).map_err(|_| {
        "The audio mix saved for this clip is invalid. Save a new mix to replace it.".to_owned()
    })?;
    if saved.version != 1
        || saved.source != identity
        || saved.tracks != probe.audio_tracks
        || saved.stream_indices != probe.audio_stream_indices
        || !valid_audio_mix(probe, &saved.gains)
    {
        return Ok(None);
    }
    Ok(Some(saved.gains))
}

fn audio_mix_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not read the audio mix saved for this clip.".into()),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 64 * 1024 {
        return Err(
            "The audio mix saved for this clip is invalid. Save a new mix to replace it.".into(),
        );
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(64 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|_| "Could not read the audio mix saved for this clip.".to_owned())?;
    if bytes.len() > 64 * 1024 {
        return Err("The audio mix saved for this clip is too large.".into());
    }
    Ok(Some(bytes))
}

pub(crate) fn save_audio_mix(
    input: &Path,
    probe: &library::ClipProbe,
    gains: &[f32],
) -> Result<(), String> {
    write_audio_mix(
        &library::app_data_dir().join("audio-mixes"),
        input,
        probe,
        gains,
    )
}

fn write_audio_mix(
    directory: &Path,
    input: &Path,
    probe: &library::ClipProbe,
    gains: &[f32],
) -> Result<(), String> {
    if !valid_audio_mix(probe, gains) {
        return Err("Set one volume between 0% and 400% for every audio source.".into());
    }
    let identity = audio_mix_identity(input)?;
    let path = audio_mix_path(directory, &identity);
    let saved = SavedAudioMix {
        version: 1,
        source: identity.clone(),
        tracks: probe.audio_tracks.clone(),
        stream_indices: probe.audio_stream_indices.clone(),
        gains: gains.to_vec(),
    };
    let bytes = serde_json::to_vec(&saved)
        .map_err(|_| "Could not prepare this audio mix to save.".to_owned())?;
    if bytes.len() > 64 * 1024 {
        return Err("This clip has too many audio sources to save its mix.".into());
    }
    if audio_mix_identity(input)? != identity {
        return Err("This clip changed while saving. Reopen it before saving the mix.".into());
    }
    library::atomic_write(&path, &bytes)
}

pub fn trim_clip(
    input: &Path,
    output_directory: &Path,
    start: f64,
    end: f64,
) -> Result<PathBuf, String> {
    trim_with_mix(input, output_directory, start, end, &[])
}

pub fn trim_with_mix(
    input: &Path,
    output_directory: &Path,
    start: f64,
    end: f64,
    gains: &[f32],
) -> Result<PathBuf, String> {
    if !input.is_file()
        || !start.is_finite()
        || !end.is_finite()
        || start < 0.0
        || end - start < 0.001
    {
        return Err("Choose a start time before the end time.".into());
    }
    let source = library::probe_clip(input)?;
    export_selection(input, output_directory, start, end, &source, gains)
}

fn export_selection(
    input: &Path,
    output_directory: &Path,
    start: f64,
    end: f64,
    source: &library::ClipProbe,
    gains: &[f32],
) -> Result<PathBuf, String> {
    if start >= source.duration_seconds || end > source.duration_seconds + 0.001 {
        return Err("Keep the selection within the video’s duration.".into());
    }
    if !gains.is_empty() && gains.len() != source.audio_tracks.len() {
        return Err("The audio tracks have changed. Reopen the video and try again.".into());
    }
    if !valid_track_gains(gains) {
        return Err("Set each track’s volume between 0% and 400%.".into());
    }
    let length = end.min(source.duration_seconds) - start;
    library::validate_output_directory(output_directory)?;
    fs::create_dir_all(output_directory).map_err(|e| e.to_string())?;
    let output = output_directory.join(format!(
        "Kidal-Trim-{}.mp4",
        chrono::Local::now().format("%Y%m%d-%H%M%S-%3f")
    ));
    let temporary_output = output_directory.join(format!(
        ".Kidal-Trim-{}.mp4.partial",
        library::unique_suffix()
    ));
    fs::File::create_new(&temporary_output)
        .map_err(|error| format!("Couldn’t create the clip. {error}"))?;
    let result =
        encode_clip(input, &temporary_output, start, length, source, gains).and_then(|_| {
            library::publish_clip(&temporary_output, &output)
                .map_err(|error| format!("Couldn’t save the finished clip. {error}"))
        });
    if result.is_err() {
        let _ = fs::remove_file(&temporary_output);
    }
    result.map(|_| output)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoPath {
    Copy,
    Nvenc,
    Software,
}

fn can_copy_video(input: &Path, start: f64, complete: bool) -> bool {
    let mut command = library::hidden_command(library::ffprobe_program());
    command
        .args([
            "-v",
            "error",
            "-select_streams",
            "V:0",
            "-read_intervals",
            &format!("{start:.6}%+#1"),
            "-show_entries",
            "stream=codec_name,has_b_frames,start_time,pix_fmt:packet=pts_time,flags",
            "-of",
            "json",
        ])
        .arg(input)
        .stdin(Stdio::null());
    let Some(info) = library::run_media_command(command, Duration::from_secs(5))
        .ok()
        .filter(|result| result.status.success())
        .and_then(|result| serde_json::from_slice::<serde_json::Value>(&result.stdout).ok())
    else {
        return false;
    };
    let video = &info["streams"][0];
    if video["codec_name"] != "h264" || video["pix_fmt"] != "yuv420p" {
        return false;
    }
    if complete {
        return true;
    }
    if video["has_b_frames"] != 0 || video["start_time"] != "0.000000" {
        return false;
    }
    let packet = &info["packets"][0];
    start == 0.0
        || (packet["flags"]
            .as_str()
            .is_some_and(|flags| flags.starts_with('K') && !flags.contains('D'))
            && packet["pts_time"]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|pts| (pts - start).abs() <= 0.000001))
}

fn encode_clip(
    input: &Path,
    temporary_output: &Path,
    start: f64,
    length: f64,
    source: &library::ClipProbe,
    gains: &[f32],
) -> Result<(), String> {
    let complete = start == 0.0 && length == source.duration_seconds;
    let copy = can_copy_video(input, start, complete);
    let tracks = if gains.is_empty() {
        source.audio_tracks.len()
    } else {
        usize::from(gains.iter().any(|gain| *gain > 0.0))
    };
    let timeout = Duration::from_secs_f64((length * 10.0).clamp(60.0, 1800.0));
    for path in [VideoPath::Copy, VideoPath::Nvenc, VideoPath::Software] {
        if path == VideoPath::Copy && !copy {
            continue;
        }
        let mut command = library::hidden_command(library::ffmpeg_program());
        command.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-xerror",
        ]);
        if start > 0.0 {
            command.args(["-ss", &format!("{start:.6}")]);
        }
        command
            .arg("-i")
            .arg(input)
            .args(["-t", &format!("{length:.6}"), "-map", "0:V:0"]);
        if gains.is_empty() {
            command.args(["-map", "0:a?"]);
            for (index, label) in source.audio_tracks.iter().enumerate() {
                command.args([
                    &format!("-metadata:s:a:{index}"),
                    &format!("handler_name={label}"),
                ]);
            }
        } else if tracks == 0 {
            command.arg("-an");
        } else {
            command.args([
                "-filter_complex",
                &mix_filter(&source.audio_stream_indices, gains),
                "-map",
                "[mix]",
                "-metadata:s:a:0",
                "handler_name=Mix",
            ]);
        }
        if path == VideoPath::Copy {
            command.args([
                "-c:v",
                "copy",
                "-avoid_negative_ts",
                "disabled",
                "-use_editlist",
                "1",
            ]);
        } else {
            command.args([
                "-vf",
                "setpts=PTS-STARTPTS,pad=ceil(iw/2)*2:ceil(ih/2)*2",
                "-pix_fmt",
                "yuv420p",
            ]);
            if path == VideoPath::Nvenc {
                command.args([
                    "-c:v",
                    "h264_nvenc",
                    "-preset",
                    "p4",
                    "-tune",
                    "hq",
                    "-rc",
                    "vbr",
                    "-cq",
                    "17",
                    "-b:v",
                    "0",
                    "-maxrate",
                    "60M",
                    "-bufsize",
                    "80M",
                    "-spatial-aq",
                    "1",
                    "-aq-strength",
                    "7",
                    "-bf",
                    "0",
                ]);
            } else {
                command.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "17"]);
            }
        }
        if path == VideoPath::Copy && complete && gains.is_empty() {
            command.args(["-c:a", "copy"]);
        } else {
            command.args(["-c:a", "aac", "-b:a", "160k"]);
        }
        command
            .args([
                "-movie_timescale",
                "90000",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ])
            .arg(temporary_output)
            .stdin(Stdio::null());
        let result = library::run_media_command(command, timeout)?;
        if result.status.success()
            && let Ok(probe) = library::read_video_info(temporary_output)
            && probe.audio_tracks.len() == tracks
            && (probe.duration_seconds - length).abs() <= 1.0 / source.frame_rate.max(1.0) + 0.002
        {
            return Ok(());
        }
    }
    Err("Couldn’t export the selected range. Check that the clip plays and you have enough disk space.".into())
}

fn mix_filter(stream_indices: &[u32], gains: &[f32]) -> String {
    let mut filter = String::new();
    let mut inputs = String::new();
    let mut count = 0;
    for (index, gain) in gains.iter().enumerate() {
        if *gain == 0.0 {
            continue;
        }
        let source = match stream_indices.get(index) {
            Some(stream) if *stream != u32::MAX => format!("0:{stream}"),
            _ => format!("0:a:{index}"),
        };
        filter.push_str(&format!(
            "[{source}]aresample=48000:async=1:first_pts=0,aformat=channel_layouts=stereo,volume={gain}[track{index}];"
        ));
        inputs.push_str(&format!("[track{index}]"));
        count += 1;
    }
    let limiter = if gains.iter().any(|gain| *gain > 1.0) {
        format!(
            "aeval=exprs='if(gt(abs(val(ch)),{MIX_KNEE}),sgn(val(ch))*({MIX_KNEE}+{MIX_HEADROOM}*tanh((abs(val(ch))-{MIX_KNEE})/{MIX_HEADROOM})),val(ch))':c=same"
        )
    } else {
        "asoftclip=type=hard".to_owned()
    };
    format!("{filter}{inputs}amix=inputs={count}:normalize=0:duration=longest,{limiter}[mix]")
}
