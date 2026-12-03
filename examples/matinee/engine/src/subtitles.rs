//! Subtitles, drawn into each frame before it goes to the ring: nothing
//! the window draws can sit over `ui.video`'s native view. Text formats go
//! through libass (`ass`), picture formats (PGS, VobSub) are blended as
//! they are (`bitmaps`); both draw through `blend`.

#![allow(unsafe_code, reason = "FFmpeg's decoder context")]

// keep-sorted start
mod ass;
mod bitmaps;
mod blend;
// keep-sorted end

pub use blend::Transfer;
use {
    ass::Ass,
    bitmaps::Bitmaps,
    blend::Target,
    ffmpeg_next::{self as ffmpeg, Rational, ffi},
    moonframe_frames::FrameInfo,
};

enum Drawer {
    Text(Ass),
    Pictures(Bitmaps),
}

/// One subtitle stream: its decoder, and what draws it.
pub struct Subtitles {
    decoder: ffmpeg::decoder::Subtitle,
    base: Rational,
    drawer: Drawer,
    transfer: Transfer,
}

// SAFETY: libass's objects are used by one thread at a time, behind the
// player's mutex.
unsafe impl Send for Subtitles {}

impl Subtitles {
    /// For the stream at `index` in `input`, over video of `size`.
    pub fn open(
        input: &ffmpeg::format::context::Input,
        index: usize,
        size: (u32, u32),
        transfer: Transfer,
    ) -> Result<Self, String> {
        let stream = input.stream(index).ok_or("no such subtitle stream")?;
        let base = stream.time_base();
        let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .and_then(|context| context.decoder().subtitle())
            .map_err(|error| format!("subtitle decoder: {error}"))?;
        let context = unsafe { &*decoder.as_ptr() };
        let text = unsafe { ffi::avcodec_descriptor_get(context.codec_id).as_ref() }
            .is_some_and(|descriptor| descriptor.props & ffi::AV_CODEC_PROP_TEXT_SUB != 0);
        let drawer = if text {
            let header = if context.subtitle_header.is_null() || context.subtitle_header_size <= 0 {
                &[][..]
            } else {
                unsafe {
                    std::slice::from_raw_parts(
                        context.subtitle_header,
                        context.subtitle_header_size as usize,
                    )
                }
            };
            Drawer::Text(Ass::new(input, header)?)
        } else {
            let canvas = if context.width > 0 && context.height > 0 {
                (context.width as u32, context.height as u32)
            } else {
                size
            };
            Drawer::Pictures(Bitmaps::new(canvas))
        };
        Ok(Self {
            decoder,
            base,
            drawer,
            transfer,
        })
    }

    /// Takes one packet of the stream, whose timeline starts at `origin`
    /// seconds.
    pub fn feed(&mut self, packet: &ffmpeg::Packet, origin: f64) {
        let mut subtitle = ffmpeg::Subtitle::new();
        if !matches!(self.decoder.decode(packet, &mut subtitle), Ok(true)) {
            return;
        }
        let seconds = |at: i64| at as f64 * f64::from(self.base);
        let Some(at) = packet.pts().or(packet.dts()).map(|at| seconds(at) - origin) else {
            return;
        };
        let start = at + f64::from(subtitle.start()) / 1000.;
        // A packet's duration if it has one; else the subtitle's end,
        // which picture formats leave open (shown until the next).
        let end = match packet.duration() {
            0 => match subtitle.end() {
                0 | u32::MAX => None,
                end => Some(at + f64::from(end) / 1000.),
            },
            length => Some(at + seconds(length)),
        };
        match &mut self.drawer {
            Drawer::Text(ass) => {
                let milliseconds = |value: f64| (value * 1000.) as i64;
                let duration = end.map_or(5000, |end| milliseconds(end - start)).max(1);
                for rect in subtitle.rects() {
                    if let ffmpeg::codec::subtitle::Rect::Ass(event) = rect {
                        ass.event(event.get(), milliseconds(start), duration);
                    }
                }
            },
            Drawer::Pictures(bitmaps) => bitmaps.event(start, end, subtitle.rects()),
        }
    }

    /// Draws what shows at `seconds` into a frame's planes.
    pub fn blend(&mut self, info: &FrameInfo, planes: &mut [u8], seconds: f64) {
        let mut target = Target {
            info,
            planes,
            transform: info.yuv.transform(info.format),
            transfer: self.transfer,
        };
        match &mut self.drawer {
            Drawer::Text(ass) => ass.draw(&mut target, seconds),
            Drawer::Pictures(bitmaps) => bitmaps.draw(&mut target, seconds),
        }
    }
}

/// How the video stream encodes values, from its transfer.
pub fn transfer(parameters: &ffmpeg::codec::Parameters) -> Transfer {
    use ffi::AVColorTransferCharacteristic::*;
    match unsafe { (*parameters.as_ptr()).color_trc } {
        AVCOL_TRC_SMPTE2084 => Transfer::Pq,
        AVCOL_TRC_ARIB_STD_B67 => Transfer::Hlg,
        _ => Transfer::Sdr,
    }
}
