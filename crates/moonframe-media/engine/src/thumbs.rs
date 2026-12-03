//! Thumbnails: small PNGs of a file's picture at even steps, for a timeline
//! to lay along a clip (`ui.image` shows them). Kept in the file's cache
//! folder with an index, `thumbs.json`, written last: its presence says
//! they are all there.

use {
    crate::{cache, video::VideoSource},
    ffmpeg_next::{self as ffmpeg, codec, format::Pixel, util::frame::Video as Frame},
    serde_json::{Value, json},
    std::path::Path,
};

/// Thumbnails are this tall; as wide as the picture's shape makes them.
pub const HEIGHT: u32 = 108;
/// At most this many a file, at least one every `STEP` seconds.
const MOST: usize = 48;
const STEP: f64 = 2.;

/// The thumbnails of `path`, made in `dir` unless they are there already:
/// `{ every, width, height, files }`, the file for time `t` being
/// `files[floor(t / every)]`.
pub fn thumbs(path: &str, dir: &Path, duration: f64) -> Result<Value, String> {
    let index = dir.join("thumbs.json");
    if let Ok(text) = std::fs::read_to_string(&index)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
    {
        return Ok(value);
    }
    let count = ((duration / STEP).ceil() as usize).clamp(1, MOST);
    let every = if duration > 0. {
        duration / count as f64
    } else {
        STEP
    };
    let mut source = VideoSource::open(path)?;
    let (source_width, source_height) = source.size();
    let width = ((f64::from(HEIGHT) * f64::from(source_width) / f64::from(source_height.max(1)))
        .round() as u32
        & !1)
        .max(2);
    let mut encoder = png_encoder(width, HEIGHT)?;
    let mut files = Vec::new();
    for at in (0..count).map(|i| i as f64 * every) {
        let Some(frame) = source.rgba_at(at, width, HEIGHT)? else {
            continue;
        };
        let rgb = drop_alpha(frame);
        let file = dir.join(format!("thumb-{:02}.png", files.len()));
        cache::write(&file, &encode(&mut encoder, &rgb)?)?;
        files.push(file.to_string_lossy().into_owned());
    }
    let value = json!({ "every": every, "width": width, "height": HEIGHT, "files": files });
    cache::write(&index, value.to_string().as_bytes())?;
    Ok(value)
}

fn png_encoder(width: u32, height: u32) -> Result<ffmpeg::encoder::Video, String> {
    let codec = ffmpeg::encoder::find(codec::Id::PNG).ok_or("no PNG encoder in this FFmpeg")?;
    let mut encoder = codec::context::Context::new_with_codec(codec)
        .encoder()
        .video()
        .map_err(|error| format!("PNG encoder: {error}"))?;
    encoder.set_width(width);
    encoder.set_height(height);
    encoder.set_format(Pixel::RGB24);
    encoder.set_time_base((1, 25));
    encoder
        .open()
        .map_err(|error| format!("PNG encoder: {error}"))
}

/// RGBA rows as a tightly packed RGB24 frame.
fn drop_alpha(rgba: &Frame) -> Frame {
    let (width, height) = (rgba.width() as usize, rgba.height() as usize);
    let mut rgb = Frame::new(Pixel::RGB24, rgba.width(), rgba.height());
    let (from_stride, to_stride) = (rgba.stride(0), rgb.stride(0));
    let from = rgba.data(0);
    let to = rgb.data_mut(0);
    for row in 0..height {
        for x in 0..width {
            let (a, b) = (row * from_stride + x * 4, row * to_stride + x * 3);
            to[b..b + 3].copy_from_slice(&from[a..a + 3]);
        }
    }
    rgb
}

fn encode(encoder: &mut ffmpeg::encoder::Video, frame: &Frame) -> Result<Vec<u8>, String> {
    encoder
        .send_frame(frame)
        .map_err(|error| format!("PNG: {error}"))?;
    let mut packet = ffmpeg::Packet::empty();
    encoder
        .receive_packet(&mut packet)
        .map_err(|error| format!("PNG: {error}"))?;
    Ok(packet.data().unwrap_or_default().to_vec())
}
