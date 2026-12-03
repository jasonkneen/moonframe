//! Exporting a document to a movie: each frame drawn at full size by the
//! same compositor the preview uses, encoded by VideoToolbox (H.264 or
//! HEVC), its sound mixed by the same mixer and encoded as AAC, into an
//! .mp4 that starts playing before it is all downloaded (`+faststart`).
//!
//! It runs on a thread of its own, with readers of its own, so the preview
//! plays on meanwhile. The movie is written beside its path and moved
//! there once whole; a cancel or a failure leaves nothing.

#![allow(unsafe_code, reason = "FFmpeg's C API: colour tags and the HEVC tag")]

use {
    crate::render::{Compositor, Mixer},
    ffmpeg_next::{
        self as ffmpeg, ChannelLayout, Dictionary, Rational, codec, ffi,
        format::{Pixel, Sample, sample},
        util::frame::{Audio as AudioFrame, Video as VideoFrame},
    },
    moonframe_edit::{Document, TrackKind},
    serde_json::{Value, json},
    std::{
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex, PoisonError,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Instant,
    },
};

/// What to make.
#[derive(Clone, Debug)]
pub struct Options {
    pub path: PathBuf,
    pub hevc: bool,
    /// The movie's size; the document's when not given.
    pub size: Option<(u32, u32)>,
    /// Bits a second of picture; about 0.12 bits a pixel a frame if not
    /// given.
    pub bitrate: Option<usize>,
}

impl Options {
    /// `{ path, codec = "h264" | "hevc", width, height, bitrate }`.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let path = value
            .get("path")
            .or(Some(value))
            .and_then(Value::as_str)
            .ok_or("export needs a `path`")?;
        let number = |key: &str| value.get(key).and_then(Value::as_f64);
        let hevc = match value.get("codec").and_then(Value::as_str) {
            None | Some("h264" | "avc") => false,
            Some("hevc" | "h265") => true,
            Some(other) => return Err(format!("no `{other}` codec: h264 or hevc")),
        };
        Ok(Self {
            path: PathBuf::from(expand(path)),
            hevc,
            size: number("width")
                .zip(number("height"))
                .map(|(w, h)| (w as u32 & !1, h as u32 & !1)),
            bitrate: number("bitrate").map(|rate| rate as usize),
        })
    }
}

fn expand(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_owned(),
    }
}

/// How an export goes, as `app.media.export`.
#[derive(Clone, Debug)]
pub struct Progress {
    pub path: String,
    /// `running`, `done`, `failed` or `cancelled`.
    pub state: &'static str,
    pub progress: f64,
    pub error: Option<String>,
    pub seconds: f64,
}

pub struct Export {
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    began: Instant,
    thread: Option<thread::JoinHandle<()>>,
}

impl Export {
    pub fn start(document: Document, options: Options) -> Self {
        let progress = Arc::new(Mutex::new(Progress {
            path: options.path.to_string_lossy().into_owned(),
            state: "running",
            progress: 0.,
            error: None,
            seconds: 0.,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let began = Instant::now();
        let (told, stop) = (progress.clone(), cancel.clone());
        let thread = thread::Builder::new()
            .name("export".into())
            .spawn(move || {
                let report = |done: f64| {
                    told.lock().unwrap_or_else(PoisonError::into_inner).progress = done;
                };
                let result = run(&document, &options, &report, &stop);
                let mut progress = told.lock().unwrap_or_else(PoisonError::into_inner);
                progress.seconds = began.elapsed().as_secs_f64();
                match result {
                    Ok(()) => {
                        progress.state = "done";
                        progress.progress = 1.;
                    },
                    Err(_) if stop.load(Ordering::Acquire) => progress.state = "cancelled",
                    Err(error) => {
                        progress.state = "failed";
                        progress.error = Some(error);
                    },
                }
            })
            .ok();
        Self {
            progress,
            cancel,
            began,
            thread,
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    pub fn state(&self) -> Value {
        let progress = self
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let seconds = if progress.state == "running" {
            self.began.elapsed().as_secs_f64()
        } else {
            progress.seconds
        };
        json!({
            "path": progress.path,
            "state": progress.state,
            "progress": (progress.progress * 1000.).round() / 1000.,
            "error": progress.error,
            "seconds": (seconds * 10.).round() / 10.,
        })
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The frame rate as a fraction: whole rates as they are, NTSC's as
/// thousands over 1001.
fn rational(fps: f64) -> Rational {
    if (fps - fps.round()).abs() < 1e-3 {
        Rational::new(fps.round().max(1.) as i32, 1)
    } else {
        Rational::new((fps * 1001.).round() as i32, 1001)
    }
}

fn run(
    document: &Document,
    options: &Options,
    report: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let partial = partial_path(&options.path);
    let result = write(document, options, &partial, report, cancel);
    match result {
        Ok(()) => std::fs::rename(&partial, &options.path)
            .map_err(|error| format!("{}: {error}", options.path.display())),
        Err(error) => {
            let _ = std::fs::remove_file(&partial);
            Err(error)
        },
    }
}

fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    path.with_file_name(name)
}

fn fail(what: &'static str) -> impl Fn(ffmpeg::Error) -> String {
    move |error| format!("{what}: {error}")
}

fn write(
    document: &Document,
    options: &Options,
    path: &Path,
    report: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<(), String> {
    let (width, height) = options
        .size
        .unwrap_or((document.width & !1, document.height & !1));
    if width < 2 || height < 2 {
        return Err("export needs a size".into());
    }
    let fps = if document.fps > 0. {
        document.fps
    } else {
        25.
    };
    let frame_rate = rational(fps);
    let mut output = ffmpeg::format::output_as(&path, "mp4").map_err(fail("output"))?;
    let global = output
        .format()
        .flags()
        .contains(ffmpeg::format::Flags::GLOBAL_HEADER);

    let mut video = video_encoder(options, width, height, frame_rate, fps, global)?;
    let codec = video.codec().ok_or("no video codec")?;
    let mut stream = output.add_stream(codec).map_err(fail("video stream"))?;
    stream.set_parameters(&video);
    stream.set_time_base(video.time_base());
    if options.hevc {
        // SAFETY: the stream's parameters are allocated with it; QuickTime
        // plays HEVC tagged `hvc1` only.
        unsafe { (*(*stream.as_mut_ptr()).codecpar).codec_tag = u32::from_le_bytes(*b"hvc1") };
    }
    let video_index = stream.index();

    let sounds = document
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Audio && !track.clips.is_empty());
    let rate = document.sample_rate.max(8000);
    let mut audio = if sounds {
        Some(audio_encoder(rate, global)?)
    } else {
        None
    };
    let audio_index = match &audio {
        Some(encoder) => {
            let codec = encoder.codec().ok_or("no audio codec")?;
            let mut stream = output.add_stream(codec).map_err(fail("audio stream"))?;
            stream.set_parameters(encoder);
            stream.set_time_base(encoder.time_base());
            Some(stream.index())
        },
        None => None,
    };

    let mut header = Dictionary::new();
    header.set("movflags", "+faststart");
    output.write_header_with(header).map_err(fail("header"))?;
    let base = |index: usize| output.stream(index).map(|stream| stream.time_base());
    let video_base = base(video_index).ok_or("no video stream")?;
    let audio_base = audio_index.and_then(base);

    let mut compositor = Compositor::new(width, height);
    let mut mixer = Mixer::new(rate, 2);
    let mut nv12 = VideoFrame::new(Pixel::NV12, width, height);
    let duration = document.duration();
    let total = ((duration * fps).ceil() as i64).max(1);
    let frame_size = audio
        .as_ref()
        .map_or(1024, |encoder| encoder.frame_size().max(1) as usize);
    let mut sound_written = 0usize;
    for number in 0..total {
        if cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        let canvas = compositor.draw(document, number as f64 / fps, width, height);
        let (luma, chroma) = canvas.to_nv12();
        let row = width as usize;
        for (plane, packed) in [luma, chroma].iter().enumerate() {
            let stride = nv12.stride(plane);
            let data = nv12.data_mut(plane);
            for (y, line) in packed.chunks(row).enumerate() {
                data[y * stride..y * stride + row].copy_from_slice(line);
            }
        }
        nv12.set_pts(Some(number));
        video.send_frame(&nv12).map_err(fail("video encode"))?;
        drain(&mut video, video_index, video_base, &mut output)?;
        if let (Some(encoder), Some(index), Some(stream_base)) =
            (&mut audio, audio_index, audio_base)
        {
            let due = (((number + 1) as f64 / fps) * f64::from(rate)).round() as usize;
            let last = number + 1 == total;
            while sound_written + frame_size <= due || (last && sound_written < due) {
                let count = frame_size.min(due - sound_written);
                let at = sound_written as f64 / f64::from(rate);
                let samples = mixer.mix(document, at, count);
                let mut frame = AudioFrame::new(
                    Sample::F32(sample::Type::Planar),
                    count,
                    ChannelLayout::STEREO,
                );
                frame.set_rate(rate);
                for channel in 0..2 {
                    let plane = frame.plane_mut::<f32>(channel);
                    for (slot, pair) in plane.iter_mut().zip(samples.chunks(2)) {
                        *slot = pair.get(channel).copied().unwrap_or(0.);
                    }
                }
                frame.set_pts(Some(sound_written as i64));
                encoder.send_frame(&frame).map_err(fail("audio encode"))?;
                drain(encoder, index, stream_base, &mut output)?;
                sound_written += count;
            }
        }
        report((number + 1) as f64 / total as f64);
    }
    video.send_eof().map_err(fail("video encode"))?;
    drain(&mut video, video_index, video_base, &mut output)?;
    if let (Some(encoder), Some(index), Some(stream_base)) = (&mut audio, audio_index, audio_base) {
        encoder.send_eof().map_err(fail("audio encode"))?;
        drain(encoder, index, stream_base, &mut output)?;
    }
    output.write_trailer().map_err(fail("trailer"))?;
    Ok(())
}

/// VideoToolbox's encoder for the codec asked, else FFmpeg's own.
fn video_encoder(
    options: &Options,
    width: u32,
    height: u32,
    frame_rate: Rational,
    fps: f64,
    global: bool,
) -> Result<ffmpeg::encoder::Video, String> {
    let (hardware, id) = if options.hevc {
        ("hevc_videotoolbox", codec::Id::HEVC)
    } else {
        ("h264_videotoolbox", codec::Id::H264)
    };
    let codec = ffmpeg::encoder::find_by_name(hardware)
        .or_else(|| ffmpeg::encoder::find(id))
        .ok_or_else(|| format!("no {hardware} or other {id:?} encoder in this FFmpeg"))?;
    let mut context = codec::context::Context::new_with_codec(codec);
    if global {
        context.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut encoder = context
        .encoder()
        .video()
        .map_err(|error| format!("video encoder: {error}"))?;
    encoder.set_width(width);
    encoder.set_height(height);
    encoder.set_format(Pixel::NV12);
    encoder.set_time_base(frame_rate.invert());
    encoder.set_frame_rate(Some(frame_rate));
    encoder.set_gop((fps * 2.).round() as u32);
    let bitrate = options
        .bitrate
        .unwrap_or_else(|| (f64::from(width) * f64::from(height) * fps * 0.12) as usize);
    encoder.set_bit_rate(bitrate);
    // SAFETY: plain fields of the encoder's context, set before it opens.
    unsafe {
        let raw = encoder.as_mut_ptr();
        (*raw).color_primaries = ffi::AVColorPrimaries::AVCOL_PRI_BT709;
        (*raw).color_trc = ffi::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        (*raw).colorspace = ffi::AVColorSpace::AVCOL_SPC_BT709;
        (*raw).color_range = ffi::AVColorRange::AVCOL_RANGE_MPEG;
    }
    let mut settings = Dictionary::new();
    // VideoToolbox may fall back to Apple's software encoder.
    settings.set("allow_sw", "1");
    encoder
        .open_with(settings)
        .map_err(|error| format!("video encoder {}: {error}", codec.name()))
}

fn audio_encoder(rate: u32, global: bool) -> Result<ffmpeg::encoder::Audio, String> {
    let codec = ffmpeg::encoder::find(codec::Id::AAC).ok_or("no AAC encoder in this FFmpeg")?;
    let mut context = codec::context::Context::new_with_codec(codec);
    if global {
        context.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut encoder = context
        .encoder()
        .audio()
        .map_err(|error| format!("audio encoder: {error}"))?;
    encoder.set_rate(rate as i32);
    encoder.set_channel_layout(ChannelLayout::STEREO);
    encoder.set_format(Sample::F32(sample::Type::Planar));
    encoder.set_bit_rate(192_000);
    encoder.set_time_base((1, rate as i32));
    encoder
        .open_as(codec)
        .map_err(|error| format!("audio encoder: {error}"))
}

/// Writes what `encoder` has ready to the stream `index`.
fn drain(
    encoder: &mut ffmpeg::encoder::Encoder,
    index: usize,
    stream_base: Rational,
    output: &mut ffmpeg::format::context::Output,
) -> Result<(), String> {
    let base = encoder.time_base();
    let mut packet = ffmpeg::Packet::empty();
    while encoder.receive_packet(&mut packet).is_ok() {
        packet.set_stream(index);
        packet.rescale_ts(base, stream_base);
        packet
            .write_interleaved(output)
            .map_err(|error| format!("writing: {error}"))?;
    }
    Ok(())
}
