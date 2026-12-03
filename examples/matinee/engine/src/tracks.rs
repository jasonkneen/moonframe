//! A file's sound and subtitle tracks, as the menus list them, and the ones
//! chosen.

use {
    ffmpeg_next::{self as ffmpeg, format::context::Input, media::Type},
    serde_json::{Value, json},
};

/// The streams to play, by index in the file; `None` for none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub audio: Option<usize>,
    pub subtitles: Option<usize>,
}

/// Subtitle codecs the engine draws: every text format (through libass)
/// and the picture formats of discs and broadcasts.
fn drawable(id: ffmpeg::codec::Id) -> bool {
    use ffmpeg::codec::Id::*;
    let text = unsafe { ffmpeg::ffi::avcodec_descriptor_get(id.into()).as_ref() }
        .is_some_and(|descriptor| descriptor.props & ffmpeg::ffi::AV_CODEC_PROP_TEXT_SUB != 0);
    text || matches!(id, HDMV_PGS_SUBTITLE | DVD_SUBTITLE | DVB_SUBTITLE)
}

fn tag(stream: &ffmpeg::Stream, key: &str) -> Option<String> {
    stream.metadata().get(key).map(str::to_owned)
}

fn is_default(stream: &ffmpeg::Stream) -> bool {
    stream
        .disposition()
        .contains(ffmpeg::format::stream::Disposition::DEFAULT)
}

/// The tracks a menu offers, as the engine's state carries them.
pub fn list(input: &Input) -> Value {
    let mut audio = Vec::new();
    let mut subtitles = Vec::new();
    for stream in input.streams() {
        let parameters = stream.parameters();
        let codec = format!("{:?}", parameters.id()).to_lowercase();
        let language = tag(&stream, "language");
        let title = tag(&stream, "title");
        match parameters.medium() {
            Type::Audio => {
                let channels = unsafe { (*parameters.as_ptr()).ch_layout.nb_channels };
                audio.push(json!({
                    "index": stream.index(),
                    "codec": codec,
                    "channels": channels,
                    "language": language,
                    "title": title,
                    "default": is_default(&stream),
                }));
            },
            Type::Subtitle => subtitles.push(json!({
                "index": stream.index(),
                "codec": codec,
                "language": language,
                "title": title,
                "default": is_default(&stream),
                "forced": stream
                    .disposition()
                    .contains(ffmpeg::format::stream::Disposition::FORCED),
                // Bitmap subtitles (PGS, VobSub) aren't drawn yet.
                "drawable": drawable(parameters.id()),
            })),
            _ => {},
        }
    }
    json!({ "audio": audio, "subtitles": subtitles })
}

/// What plays when nothing was chosen: the file's best sound, and its
/// forced or default subtitles if they can be drawn.
pub fn default_choice(input: &Input) -> Choice {
    let audio = input
        .streams()
        .best(Type::Audio)
        .map(|stream| stream.index());
    let subtitles = input
        .streams()
        .filter(|stream| {
            stream.parameters().medium() == Type::Subtitle && drawable(stream.parameters().id())
        })
        .find(|stream| {
            let disposition = stream.disposition();
            disposition.contains(ffmpeg::format::stream::Disposition::FORCED)
                || disposition.contains(ffmpeg::format::stream::Disposition::DEFAULT)
        })
        .map(|stream| stream.index());
    Choice { audio, subtitles }
}

/// Whether `index` is a stream of `medium` in the file.
pub fn valid(input: &Input, index: usize, medium: Type) -> bool {
    input
        .stream(index)
        .is_some_and(|stream| stream.parameters().medium() == medium)
}
