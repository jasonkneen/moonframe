//! Video: decoded by VideoToolbox when it can (FFmpeg's `videotoolbox`
//! hardware decoder hands back `CVPixelBuffer`s), by FFmpeg in software
//! when it can't. Either way the frame lands in `ui.video`'s ring as NV12
//! (8-bit) or P010 (10-bit), copied once, row by row, straight from the
//! decoder's planes into shared memory.

#![allow(unsafe_code, reason = "FFmpeg's and CoreVideo's C APIs")]

use {
    ffmpeg_next::{
        self as ffmpeg, codec, ffi, format::Pixel, software::scaling, util::frame::Video as Frame,
    },
    moonframe_frames::{Format, FrameInfo, Matrix, Pattern, Writer, Yuv},
    std::{ffi::c_void, ptr},
};

/// The ring's name, as `ui.video { source = "matinee" }` reads it.
pub const RING: &str = "matinee";
/// Slots: one being written, one being read, and room between.
const SLOTS: u32 = 4;

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddressOfPlane(buffer: *mut c_void, plane: usize) -> *const u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferGetPixelFormatType(buffer: *mut c_void) -> u32;
    fn CVPixelBufferGetPlaneCount(buffer: *mut c_void) -> usize;
}

const READ_ONLY: u64 = 1;
const fn four(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

/// What `ui.video`'s `color` should say for a stream, and whether it is
/// HDR (so `extended`): its transfer decides, then its primaries.
pub fn color(parameters: &codec::Parameters) -> (&'static str, bool) {
    use ffi::{AVColorPrimaries::*, AVColorTransferCharacteristic::*};
    let raw = unsafe { &*parameters.as_ptr() };
    match (raw.color_trc, raw.color_primaries) {
        (AVCOL_TRC_SMPTE2084, _) => ("rec2100-pq", true),
        (AVCOL_TRC_ARIB_STD_B67, _) => ("rec2100-hlg", true),
        (_, AVCOL_PRI_BT2020) => ("rec2020", false),
        _ => ("rec709", false),
    }
}

/// A decoder, asking for VideoToolbox first.
pub fn decoder(parameters: codec::Parameters) -> Result<(ffmpeg::decoder::Video, bool), String> {
    let mut context = codec::context::Context::from_parameters(parameters)
        .map_err(|error| format!("video decoder: {error}"))?;
    let hardware = unsafe {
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
            true
        } else {
            false
        }
    };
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

/// What a frame's colour metadata says about its matrix.
fn matrix(frame: &Frame) -> Matrix {
    use ffi::AVColorSpace::*;
    match unsafe { (*frame.as_ptr()).colorspace } {
        AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL => Matrix::Bt2020,
        AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M => Matrix::Bt601,
        AVCOL_SPC_UNSPECIFIED if frame.height() < 720 => Matrix::Bt601,
        _ => Matrix::Bt709,
    }
}

fn full_range(frame: &Frame) -> bool {
    unsafe { (*frame.as_ptr()).color_range == ffi::AVColorRange::AVCOL_RANGE_JPEG }
}

/// Draws over a frame's planes on their way to the ring: subtitles.
pub type Overlay<'a> = dyn FnMut(&FrameInfo, &mut [u8]) + 'a;

/// Where decoded frames go.
pub struct Sink {
    writer: Option<(Writer, usize)>,
    scaler: Option<(scaling::Context, Pixel, u32, u32, Pixel)>,
    converted: Frame,
    /// The format of the last frame written, as views name it.
    pub format: &'static str,
}

impl Sink {
    pub fn new() -> Self {
        Self {
            writer: None,
            scaler: None,
            converted: Frame::empty(),
            format: "",
        }
    }

    /// Writes `frame`, stamped `time` (nanoseconds since the epoch), with
    /// `overlay` drawn over it.
    pub fn write(
        &mut self,
        frame: &Frame,
        time: u64,
        overlay: &mut Overlay<'_>,
    ) -> Result<(), String> {
        if frame.format() == Pixel::VIDEOTOOLBOX {
            let buffer = unsafe { (*frame.as_ptr()).data[3].cast::<c_void>() };
            if self.write_pixel_buffer(frame, buffer, time, overlay)? {
                return Ok(());
            }
            // A layout we don't copy directly: have FFmpeg bring it over.
            let mut software = Frame::empty();
            let moved =
                unsafe { ffi::av_hwframe_transfer_data(software.as_mut_ptr(), frame.as_ptr(), 0) };
            if moved < 0 {
                return Err("VideoToolbox frame transfer failed".into());
            }
            unsafe {
                (*software.as_mut_ptr()).colorspace = (*frame.as_ptr()).colorspace;
                (*software.as_mut_ptr()).color_range = (*frame.as_ptr()).color_range;
            }
            return self.write_software(&software, time, overlay);
        }
        self.write_software(frame, time, overlay)
    }

    fn ring(&mut self, bytes: usize) -> Result<&mut Writer, String> {
        if self.writer.as_ref().is_none_or(|(_, room)| *room < bytes) {
            // Drop the old ring first: the name is reused.
            self.writer = None;
            let writer = Writer::create(RING, SLOTS, bytes)
                .map_err(|error| format!("frame ring: {error}"))?;
            self.writer = Some((writer, bytes));
        }
        Ok(&mut self.writer.as_mut().expect("just made").0)
    }

    /// Copies a biplanar `CVPixelBuffer` into the ring; `false` for one of
    /// another layout.
    fn write_pixel_buffer(
        &mut self,
        frame: &Frame,
        buffer: *mut c_void,
        time: u64,
        overlay: &mut Overlay<'_>,
    ) -> Result<bool, String> {
        let kind = unsafe { CVPixelBufferGetPixelFormatType(buffer) };
        let (format, full_range) = match kind {
            k if k == four(b"420v") => (Format::Nv12, false),
            k if k == four(b"420f") => (Format::Nv12, true),
            k if k == four(b"x420") => (Format::P010, false),
            k if k == four(b"xf20") => (Format::P010, true),
            _ => return Ok(false),
        };
        if unsafe { CVPixelBufferGetPlaneCount(buffer) } != 2 {
            return Ok(false);
        }
        let info = FrameInfo {
            number: 0,
            width: frame.width(),
            height: frame.height(),
            format,
            stride: format.row_bytes(frame.width()) as u32,
            time,
            pattern: Pattern::Rggb,
            yuv: Yuv {
                matrix: matrix(frame),
                full_range,
            },
        };
        if unsafe { CVPixelBufferLockBaseAddress(buffer, READ_ONLY) } != 0 {
            return Err("could not lock a decoded frame".into());
        }
        let planes = unsafe {
            [0, 1].map(|plane| {
                (
                    CVPixelBufferGetBaseAddressOfPlane(buffer, plane),
                    CVPixelBufferGetBytesPerRowOfPlane(buffer, plane),
                )
            })
        };
        let written = self.ring(info.bytes()).and_then(|ring| {
            ring.write_with(&info, |slot| {
                unsafe { copy_planes(&info, planes, slot) };
                overlay(&info, slot);
            })
            .map_err(|error| format!("frame ring: {error}"))
        });
        unsafe { CVPixelBufferUnlockBaseAddress(buffer, READ_ONLY) };
        written?;
        self.format = format.name();
        Ok(true)
    }

    /// A software frame: NV12 and P010 as they are, anything else through
    /// the scaler into one of them.
    fn write_software(
        &mut self,
        frame: &Frame,
        time: u64,
        overlay: &mut Overlay<'_>,
    ) -> Result<(), String> {
        let deep = unsafe {
            let descriptor = ffi::av_pix_fmt_desc_get(frame.format().into());
            !descriptor.is_null() && (*descriptor).comp[0].depth > 8
        };
        let target = if deep {
            Pixel::P010LE
        } else {
            Pixel::NV12
        };
        let source = if frame.format() == target {
            frame
        } else {
            let key = (frame.format(), frame.width(), frame.height(), target);
            if self
                .scaler
                .as_ref()
                .is_none_or(|(_, format, width, height, to)| (*format, *width, *height, *to) != key)
            {
                let scaler = scaling::Context::get(
                    key.0,
                    key.1,
                    key.2,
                    target,
                    key.1,
                    key.2,
                    scaling::Flags::BILINEAR,
                )
                .map_err(|error| format!("scaler: {error}"))?;
                self.scaler = Some((scaler, key.0, key.1, key.2, key.3));
            }
            let scaler = &mut self.scaler.as_mut().expect("just made").0;
            scaler
                .run(frame, &mut self.converted)
                .map_err(|error| format!("scaler: {error}"))?;
            &self.converted
        };
        let format = if deep {
            Format::P010
        } else {
            Format::Nv12
        };
        let info = FrameInfo {
            number: 0,
            width: frame.width(),
            height: frame.height(),
            format,
            stride: format.row_bytes(frame.width()) as u32,
            time,
            pattern: Pattern::Rggb,
            yuv: Yuv {
                matrix: matrix(frame),
                full_range: full_range(frame),
            },
        };
        let planes = [0, 1].map(|plane| (source.data(plane).as_ptr(), source.stride(plane)));
        self.ring(info.bytes())?
            .write_with(&info, |slot| {
                unsafe { copy_planes(&info, planes, slot) };
                overlay(&info, slot);
            })
            .map_err(|error| format!("frame ring: {error}"))?;
        self.format = format.name();
        Ok(())
    }
}

/// Copies the luma rows, then the chroma rows, of a biplanar frame from
/// planes of any stride into `slot`'s packed rows.
///
/// # Safety
///
/// Each plane must hold its rows at its stride: `info.height` luma rows
/// and half as many chroma rows, each at least `info.stride` bytes.
unsafe fn copy_planes(info: &FrameInfo, planes: [(*const u8, usize); 2], slot: &mut [u8]) {
    let stride = info.stride as usize;
    let rows = [info.height as usize, info.height.div_ceil(2) as usize];
    let mut out = 0;
    for ((start, pitch), count) in planes.into_iter().zip(rows) {
        for row in 0..count {
            let line = unsafe { std::slice::from_raw_parts(start.add(row * pitch), stride) };
            slot[out..out + stride].copy_from_slice(line);
            out += stride;
        }
    }
}
