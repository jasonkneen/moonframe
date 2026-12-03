//! A file's pictures, by time: decoded by VideoToolbox (FFmpeg's
//! `videotoolbox` hardware decoder, as Matinee's engine does) or FFmpeg's
//! own decoder, whichever is quicker for the stream, then scaled to RGBA at
//! the size they are drawn.
//!
//! Reading on from the last frame is cheap; going back, or far ahead, seeks
//! to the keyframe before and decodes up to the time asked.

#![allow(
    unsafe_code,
    reason = "FFmpeg's C API: hardware decoding and colour details"
)]

use {
    ffmpeg_next::{
        self as ffmpeg, codec, ffi, format::Pixel, media::Type, software::scaling,
        util::frame::Video as Frame,
    },
    std::ptr,
};

/// Further ahead than this, a seek is quicker than decoding up to it.
const SEEK_AHEAD: f64 = 2.0;
/// A frame counts as showing at a time this little before its own.
const EARLY: f64 = 0.001;

/// Pixels a frame of HD has, with room for 1088-line streams.
const HD: u32 = 1920 * 1088;

/// Whether VideoToolbox should decode a stream: heavy ones (HEVC, ProRes,
/// AV1, past HD), where it is quicker. FFmpeg's use of it waits for each
/// frame in turn, so for lighter streams its own decoder, on every core, is
/// quicker to play and much quicker to scrub. `MOONFRAME_MEDIA_DECODE` set
/// to `hardware` or `software` decides instead.
fn wants_hardware(id: codec::Id, width: u32, height: u32) -> bool {
    match std::env::var("MOONFRAME_MEDIA_DECODE").as_deref() {
        Ok("hardware") => return true,
        Ok("software") => return false,
        _ => {},
    }
    matches!(id, codec::Id::HEVC | codec::Id::PRORES | codec::Id::AV1) || width * height > HD
}

/// A decoder: VideoToolbox's for a heavy stream (when it has one), else
/// FFmpeg's on every core. Whether it is VideoToolbox's.
pub fn decoder(parameters: codec::Parameters) -> Result<(ffmpeg::decoder::Video, bool), String> {
    let mut context = codec::context::Context::from_parameters(parameters)
        .map_err(|error| format!("video decoder: {error}"))?;
    // SAFETY: plain fields of a context not opened yet.
    let (width, height) = unsafe { ((*context.as_ptr()).width, (*context.as_ptr()).height) };
    let hardware = wants_hardware(context.id(), width.max(0) as u32, height.max(0) as u32)
        // SAFETY: the context is ours and not opened yet; FFmpeg takes the
        // device reference it is handed.
        && unsafe {
            let mut device: *mut ffi::AVBufferRef = ptr::null_mut();
            let made = ffi::av_hwdevice_ctx_create(
                &mut device,
                ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
                ptr::null(),
                ptr::null_mut(),
                0,
            );
            if made >= 0 {
                let raw = context.as_mut_ptr();
                (*raw).hw_device_ctx = device;
                (*raw).get_format = Some(pick_format);
            }
            made >= 0
        };
    if !hardware {
        context.set_threading(codec::threading::Config {
            kind: codec::threading::Type::Frame,
            count: 0,
            ..Default::default()
        });
    }
    let decoder = context
        .decoder()
        .video()
        .map_err(|error| format!("video decoder: {error}"))?;
    Ok((decoder, hardware))
}

/// VideoToolbox's frames when it offers them, else the first software one.
unsafe extern "C" fn pick_format(
    _: *mut ffi::AVCodecContext,
    formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    let mut at = formats;
    // SAFETY: FFmpeg hands a list ended by `AV_PIX_FMT_NONE`.
    unsafe {
        while *at != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
            if *at == ffi::AVPixelFormat::AV_PIX_FMT_VIDEOTOOLBOX {
                return *at;
            }
            at = at.add(1);
        }
        *formats
    }
}

/// A hardware frame brought into memory; a software one as it is.
fn to_memory(frame: Frame) -> Result<Frame, String> {
    if frame.format() != Pixel::VIDEOTOOLBOX {
        return Ok(frame);
    }
    let mut software = Frame::empty();
    // SAFETY: both frames are valid; the transfer allocates the new one.
    let moved = unsafe { ffi::av_hwframe_transfer_data(software.as_mut_ptr(), frame.as_ptr(), 0) };
    if moved < 0 {
        return Err("VideoToolbox frame transfer failed".into());
    }
    // SAFETY: as above; plain fields.
    unsafe {
        (*software.as_mut_ptr()).colorspace = (*frame.as_ptr()).colorspace;
        (*software.as_mut_ptr()).color_range = (*frame.as_ptr()).color_range;
        (*software.as_mut_ptr()).pts = (*frame.as_ptr()).pts;
    }
    Ok(software)
}

/// Gives `to` the colour tags of `from`, which a scaler doesn't carry.
fn copy_colour(from: &Frame, to: &mut Frame) {
    // SAFETY: plain fields of two valid frames.
    unsafe {
        (*to.as_mut_ptr()).colorspace = (*from.as_ptr()).colorspace;
        (*to.as_mut_ptr()).color_range = (*from.as_ptr()).color_range;
    }
}

/// Whether a frame's YUV follows BT.709 (HD and up, or tagged so) rather
/// than BT.601.
fn hd(frame: &Frame) -> bool {
    use ffi::AVColorSpace::*;
    // SAFETY: a plain field of a valid frame.
    match unsafe { (*frame.as_ptr()).colorspace } {
        AVCOL_SPC_BT709 | AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL => true,
        AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M => false,
        _ => frame.height() >= 720,
    }
}

fn full_range(frame: &Frame) -> bool {
    // SAFETY: a plain field of a valid frame.
    unsafe { (*frame.as_ptr()).color_range == ffi::AVColorRange::AVCOL_RANGE_JPEG }
}

/// A scaler between two formats and sizes, made again when they change,
/// with the YUV matrix and range set as the pictures say.
#[derive(Default)]
pub struct Scaler {
    made: Option<(
        (Pixel, u32, u32, Pixel, u32, u32, bool, bool),
        scaling::Context,
    )>,
}

impl Scaler {
    /// `frame` as `format` at `width` by `height`, into `out`. A YUV side
    /// is BT.709 if `hd`, BT.601 if not; RGB is full range, YUV limited
    /// unless `full`.
    pub fn run(
        &mut self,
        frame: &Frame,
        format: Pixel,
        width: u32,
        height: u32,
        out: &mut Frame,
    ) -> Result<(), String> {
        let (hd, full) = (hd(frame), full_range(frame));
        let key = (
            frame.format(),
            frame.width(),
            frame.height(),
            format,
            width,
            height,
            hd,
            full,
        );
        if self.made.as_ref().is_none_or(|(made, _)| *made != key) {
            let mut context = scaling::Context::get(
                key.0,
                key.1,
                key.2,
                format,
                width,
                height,
                scaling::Flags::BILINEAR,
            )
            .map_err(|error| format!("scaler: {error}"))?;
            set_colorspace(&mut context, hd, full, is_rgb(key.0), is_rgb(format));
            self.made = Some((key, context));
            *out = Frame::empty();
        }
        let Some((_, context)) = self.made.as_mut() else {
            return Err("scaler: not made".into());
        };
        context
            .run(frame, out)
            .map_err(|error| format!("scaler: {error}"))
    }
}

fn is_rgb(format: Pixel) -> bool {
    matches!(
        format,
        Pixel::RGBA | Pixel::BGRA | Pixel::RGB24 | Pixel::ARGB | Pixel::ABGR
    )
}

/// Tells the scaler which matrix and ranges the YUV side uses.
fn set_colorspace(
    context: &mut scaling::Context,
    hd: bool,
    full: bool,
    from_rgb: bool,
    to_rgb: bool,
) {
    let space = if hd {
        ffi::SWS_CS_ITU709
    } else {
        ffi::SWS_CS_ITU601
    };
    // SAFETY: the context is valid; the coefficient tables are FFmpeg's
    // own statics.
    unsafe {
        let table = ffi::sws_getCoefficients(space);
        let range = |rgb: bool| i32::from(rgb || full);
        ffi::sws_setColorspaceDetails(
            context.as_mut_ptr(),
            table,
            range(from_rgb),
            table,
            range(to_rgb),
            0,
            1 << 16,
            1 << 16,
        );
    }
}

/// One file's pictures, read in order and sought when that's quicker.
pub struct VideoSource {
    input: ffmpeg::format::context::Input,
    stream: usize,
    base: f64,
    origin: f64,
    decoder: ffmpeg::decoder::Video,
    /// The frame showing at the last time asked, and its time.
    current: Option<(f64, Frame)>,
    /// The next frame, decoded ahead to know `current` is the one.
    next: Option<(f64, Frame)>,
    /// The decoder was told the file ended.
    drained: bool,
    /// Where it last sought to.
    sought: Option<f64>,
    resizer: Scaler,
    resized: Frame,
    scaler: Scaler,
    scaled: Frame,
}

impl VideoSource {
    pub fn open(path: &str) -> Result<Self, String> {
        let input = ffmpeg::format::input(&path).map_err(|error| format!("{path}: {error}"))?;
        let stream = input
            .streams()
            .best(Type::Video)
            .ok_or_else(|| format!("{path}: no video"))?;
        let (index, base) = (stream.index(), f64::from(stream.time_base()));
        let (decoder, _) = decoder(stream.parameters())?;
        let origin = origin(&input);
        Ok(Self {
            input,
            stream: index,
            base,
            origin,
            decoder,
            current: None,
            next: None,
            drained: false,
            sought: None,
            resizer: Scaler::default(),
            resized: Frame::empty(),
            scaler: Scaler::default(),
            scaled: Frame::empty(),
        })
    }

    /// The frame showing at `at` seconds into the file: the last one
    /// starting by then. None before the first or if there is no picture.
    pub fn frame_at(&mut self, at: f64) -> Result<Option<&Frame>, String> {
        // Where decoding stands: the frame showing, else the last seek.
        let stands = self.current.as_ref().map(|(time, _)| *time).or(self.sought);
        let seek = stands
            .is_none_or(|time| at + EARLY < time || (at > time + SEEK_AHEAD && !self.drained));
        if seek {
            self.seek(at);
        }
        loop {
            match &self.next {
                Some((time, _)) if *time <= at + EARLY => self.current = self.next.take(),
                Some(_) => break,
                None if self.drained => break,
                None => self.next = self.decode()?,
            }
        }
        Ok(self.current.as_ref().map(|(_, frame)| frame))
    }

    /// The frame `frame_at` found, scaled to RGBA at `width` by `height`.
    pub fn rgba_at(&mut self, at: f64, width: u32, height: u32) -> Result<Option<&Frame>, String> {
        if self.frame_at(at)?.is_none() {
            return Ok(None);
        }
        let Some((_, frame)) = &self.current else {
            return Ok(None);
        };
        if (frame.width(), frame.height()) == (width, height) {
            self.scaler
                .run(frame, Pixel::RGBA, width, height, &mut self.scaled)?;
        } else {
            // Scaled as YUV first, then turned to RGB at its new size:
            // swscale has fast paths for each step, none for both at once.
            self.resizer
                .run(frame, Pixel::YUV420P, width, height, &mut self.resized)?;
            copy_colour(frame, &mut self.resized);
            self.scaler
                .run(&self.resized, Pixel::RGBA, width, height, &mut self.scaled)?;
        }
        Ok(Some(&self.scaled))
    }

    /// The size of the pictures, once one is decoded; else the stream's.
    pub fn size(&self) -> (u32, u32) {
        match &self.current {
            Some((_, frame)) => (frame.width(), frame.height()),
            None => (self.decoder.width(), self.decoder.height()),
        }
    }

    fn seek(&mut self, at: f64) {
        let stamp = ((at + self.origin) * f64::from(ffi::AV_TIME_BASE)) as i64;
        if let Err(error) = self.input.seek(stamp, ..stamp) {
            eprintln!("seek to {at:.3}: {error}");
        }
        self.decoder.flush();
        self.current = None;
        self.next = None;
        self.drained = false;
        self.sought = Some(at);
    }

    /// The next frame in the file and its time; None at its end.
    fn decode(&mut self) -> Result<Option<(f64, Frame)>, String> {
        loop {
            let mut frame = Frame::empty();
            if self.decoder.receive_frame(&mut frame).is_ok() {
                let Some(stamp) = frame.timestamp().or(frame.pts()) else {
                    continue;
                };
                let time = stamp as f64 * self.base - self.origin;
                return Ok(Some((time, to_memory(frame)?)));
            }
            if self.drained {
                return Ok(None);
            }
            self.feed()?;
        }
    }

    /// Hands the decoder the next packet of its stream, or the end.
    fn feed(&mut self) -> Result<(), String> {
        let mut packet = ffmpeg::Packet::empty();
        loop {
            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() == self.stream => {
                    if let Err(error) = self.decoder.send_packet(&packet) {
                        eprintln!("video decode: {error}");
                    }
                    return Ok(());
                },
                Ok(()) => {},
                Err(ffmpeg::Error::Eof) => {
                    let _ = self.decoder.send_eof();
                    self.drained = true;
                    return Ok(());
                },
                Err(error) => return Err(format!("reading: {error}")),
            }
        }
    }
}

/// Where a container's timeline starts, seconds: subtracted from every
/// time read, so a file runs from 0.
pub fn origin(input: &ffmpeg::format::context::Input) -> f64 {
    // SAFETY: a plain field of an open context.
    let start = unsafe { (*input.as_ptr()).start_time };
    if start == ffi::AV_NOPTS_VALUE {
        0.
    } else {
        start as f64 / f64::from(ffi::AV_TIME_BASE)
    }
}
