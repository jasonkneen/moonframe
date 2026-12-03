//! Playing one file: a thread reads the container, and one each decodes
//! video and sound (`decode`). Video waits for the clock (the sound) and
//! goes to the ring when its time comes; it is dropped if it comes too
//! late. Subtitle packets go straight to libass, which draws into each
//! frame on its way to the ring.
//!
//! A seek bumps the generation: the reader seeks, and everything older
//! still in flight is thrown away.

use {
    crate::{
        clock::Clock,
        decode::{self, Item, Sound},
        input,
        output::Output,
        subtitles::{self, Subtitles},
        tracks::{self, Choice},
        video,
    },
    ffmpeg_next::{self as ffmpeg, media::Type},
    serde_json::{Value, json},
    std::{
        sync::{
            Arc, Mutex, MutexGuard, PoisonError,
            atomic::{AtomicBool, AtomicU64, Ordering},
            mpsc::{self, Receiver, SyncSender},
        },
        thread,
        time::Duration,
    },
};

/// Packets buffered per decoder.
const PACKETS: usize = 64;

/// What the player's threads share, and tell the world.
pub struct Shared {
    pub clock: Clock,
    pub generation: AtomicU64,
    pub stop: AtomicBool,
    /// A seek waits: the reader drops what it was handing a full decoder
    /// (a paused one never drains) and seeks.
    pub seek_pending: AtomicBool,
    /// Items on their way to the sound decoder.
    pub audio_waiting: AtomicU64,
    /// Where the container's timeline starts (seconds, as `f64` bits):
    /// subtracted everywhere, so playback runs from zero.
    origin: AtomicU64,
    pub written: AtomicU64,
    pub dropped: AtomicU64,
    pub ended: AtomicBool,
    /// Play once the first frame is on screen: the clock waits for it, so
    /// a start or a seek doesn't begin with frames already late.
    pub autoplay: AtomicBool,
    pub error: Mutex<Option<String>>,
    pub format: Mutex<&'static str>,
    pub subtitles: Mutex<Option<Subtitles>>,
}

/// Locks `mutex`, whatever a panicking thread left in it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Where the container's timeline starts, in seconds.
    pub fn origin(&self) -> f64 {
        f64::from_bits(self.origin.load(Ordering::Relaxed))
    }

    pub fn fail(&self, error: String) {
        *lock(&self.error) = Some(error);
    }

    pub fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Acquire) == generation && !self.stop.load(Ordering::Acquire)
    }
}

pub struct Player {
    pub file: String,
    /// HTTP headers the stream is asked with, such as a server's token:
    /// kept out of the address, which is shown and logged.
    pub headers: Option<String>,
    pub duration: f64,
    /// The streams playing, and the tracks there are.
    pub info: Value,
    pub choice: Choice,
    pub shared: Arc<Shared>,
    seeks: mpsc::Sender<f64>,
    threads: Vec<thread::JoinHandle<()>>,
    _output: Option<Output>,
}

fn spawn(
    name: &str,
    shared: &Arc<Shared>,
    work: impl FnOnce(&Shared) -> Result<(), String> + Send + 'static,
) -> Result<thread::JoinHandle<()>, String> {
    let shared = shared.clone();
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Err(error) = work(&shared) {
                shared.fail(error);
            }
        })
        .map_err(|error| error.to_string())
}

impl Player {
    /// Opens `file` at `start` seconds, with the tracks `choice` names (the
    /// file's defaults when `None`), playing once its first frame shows if
    /// `autoplay`, else paused there.
    pub fn open(
        file: &str,
        headers: Option<&str>,
        start: f64,
        choice: Option<Choice>,
        autoplay: bool,
    ) -> Result<Self, String> {
        // Made first: the input's interrupt reads its `stop`, and the
        // threads read `autoplay` from their start.
        let shared = Arc::new(Shared {
            clock: Clock::new(),
            generation: AtomicU64::new(1),
            stop: AtomicBool::new(false),
            seek_pending: AtomicBool::new(false),
            audio_waiting: AtomicU64::new(0),
            origin: AtomicU64::new(0f64.to_bits()),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            autoplay: AtomicBool::new(autoplay),
            error: Mutex::new(None),
            format: Mutex::new(""),
            subtitles: Mutex::new(None),
        });
        let mut options = ffmpeg::Dictionary::new();
        if file.contains("://") {
            // A server's stream: keep going through a dropped connection.
            options.set("reconnect", "1");
            options.set("reconnect_streamed", "1");
            options.set("reconnect_delay_max", "5");
            options.set("user_agent", "Matinee");
            // A far server pays a round trip and a slow start for each new
            // request: keep the connection for the seeks that follow, and
            // read no more than it takes to know the streams (Matroska and
            // MP4 say most of it in their headers).
            options.set("multiple_requests", "1");
            options.set("probesize", "524288");
            options.set("analyzeduration", "500000");
            // A server gone quiet fails the read after 15 s (microseconds).
            options.set("rw_timeout", "15000000");
            if let Some(headers) = headers {
                options.set("headers", headers);
            }
        }
        // The address may hold a token: errors name only what follows the
        // last slash, without its query.
        let label = file
            .rsplit('/')
            .next()
            .and_then(|last| last.split('?').next())
            .unwrap_or(file);
        let mut opened =
            input::open(file, options, &shared).map_err(|error| format!("{label}: {error}"))?;
        let input = &mut opened.input;
        #[allow(unsafe_code, reason = "a field ffmpeg-next doesn't expose")]
        // SAFETY: the context is open and owned by `input`.
        let start_time = unsafe { (*input.as_ptr()).start_time };
        if start_time != ffmpeg::ffi::AV_NOPTS_VALUE {
            let origin = start_time as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE);
            shared.origin.store(origin.to_bits(), Ordering::Relaxed);
        }
        let duration = (input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE)).max(0.);
        let mut choice = choice.unwrap_or_else(|| tracks::default_choice(input));
        choice.audio = choice
            .audio
            .filter(|index| tracks::valid(input, *index, Type::Audio));
        choice.subtitles = choice
            .subtitles
            .filter(|index| tracks::valid(input, *index, Type::Subtitle));
        let video_stream = input
            .streams()
            .best(Type::Video)
            .ok_or("no video in the file")?;
        let (video_index, video_base) = (video_stream.index(), video_stream.time_base());
        let parameters = video_stream.parameters();
        let (color, hdr) = video::color(&parameters);
        let transfer = subtitles::transfer(&parameters);
        let video_rate = f64::from(video_stream.avg_frame_rate());
        let (video_decoder, hardware) = video::decoder(parameters)?;
        let codec_name = |id: ffmpeg::codec::Id| format!("{id:?}").to_lowercase();
        let mut info = json!({
            "video": {
                "codec": codec_name(video_decoder.id()),
                "width": video_decoder.width(),
                "height": video_decoder.height(),
                "fps": video_rate,
                "hardware": hardware,
                "color": color,
                "hdr": hdr,
            },
            "audio": null,
            "tracks": tracks::list(input),
            "chosen": { "audio": choice.audio, "subtitles": choice.subtitles },
        });

        if let Some(index) = choice.subtitles {
            let size = (video_decoder.width(), video_decoder.height());
            match Subtitles::open(input, index, size, transfer) {
                Ok(subtitles) => *lock(&shared.subtitles) = Some(subtitles),
                Err(error) => {
                    eprintln!("{error}");
                    choice.subtitles = None;
                },
            }
        }

        let mut threads = Vec::new();
        let mut output = None;
        let mut audio_link = None;
        let audio = choice.audio.and_then(|index| {
            let stream = input.stream(index)?;
            let context =
                ffmpeg::codec::context::Context::from_parameters(stream.parameters()).ok()?;
            Some((index, stream.time_base(), context.decoder().audio().ok()?))
        });
        if let Some((index, base, decoder)) = audio {
            match Output::open(shared.clone()) {
                Ok(opened) => {
                    info["audio"] = json!({
                        "codec": codec_name(decoder.id()),
                        "channels": decoder.channels(),
                        "rate": decoder.rate(),
                    });
                    let sound = Sound {
                        rate: opened.rate,
                        channels: opened.channels,
                    };
                    shared.clock.use_audio(sound.rate, sound.channels, start);
                    output = Some(opened);
                    let (sender, receiver) = mpsc::sync_channel(PACKETS);
                    audio_link = Some((index, sender));
                    threads.push(spawn("audio", &shared, move |shared| {
                        decode::audio(decoder, base, &receiver, shared, sound)
                    })?);
                },
                Err(error) => eprintln!("{error}; playing without sound"),
            }
        }
        if output.is_none() {
            shared.clock.no_audio();
        }
        shared.clock.jump(start);

        let (video_sender, video_receiver) = mpsc::sync_channel(PACKETS);
        threads.push(spawn("video", &shared, move |shared| {
            decode::video(video_decoder, video_base, &video_receiver, shared)
        })?);
        let (seeks, seek_receiver) = mpsc::channel::<f64>();
        if start > 0. {
            let _ = seeks.send(start);
        }
        let subtitle_index = choice.subtitles;
        threads.push(spawn("read", &shared, move |shared| {
            let routes = Routes {
                video: (video_index, video_sender),
                audio: audio_link,
                subtitles: subtitle_index,
            };
            read(&mut opened.input, &routes, &seek_receiver, shared);
            Ok(())
        })?);
        Ok(Self {
            file: file.to_owned(),
            headers: headers.map(str::to_owned),
            duration,
            info,
            choice,
            shared,
            seeks,
            threads,
            _output: output,
        })
    }

    pub fn seek(&self, at: f64) {
        let at = at.clamp(0., self.duration.max(0.));
        self.shared.ended.store(false, Ordering::Release);
        self.shared.seek_pending.store(true, Ordering::Release);
        let _ = self.seeks.send(at);
    }

    pub fn position(&self) -> f64 {
        self.shared.clock.now().clamp(0., self.duration.max(0.))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Where the reader sends each stream's packets.
struct Routes {
    video: (usize, SyncSender<Item>),
    audio: Option<(usize, SyncSender<Item>)>,
    subtitles: Option<usize>,
}

/// Hands `item` to a decoder, waiting while it is full, but never past a
/// stop, nor (for a packet, which a seek makes stale) past a seek.
/// Whether the decoder has it.
fn send(sender: &SyncSender<Item>, mut item: Item, shared: &Shared) -> bool {
    let packet = matches!(item, Item::Packet(..));
    loop {
        match sender.try_send(item) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Disconnected(_)) => return false,
            Err(mpsc::TrySendError::Full(back)) => {
                if shared.stop.load(Ordering::Acquire)
                    || (packet && shared.seek_pending.load(Ordering::Acquire))
                {
                    return false;
                }
                item = back;
                thread::sleep(Duration::from_millis(2));
            },
        }
    }
}

/// `send` to the sound decoder, counting what is on its way to it: only
/// what it will receive, so a packet a seek drops is never counted.
fn send_audio(sender: &SyncSender<Item>, item: Item, shared: &Shared) {
    let flush = matches!(item, Item::Flush { .. });
    if !flush {
        shared.audio_waiting.fetch_add(1, Ordering::AcqRel);
    }
    if !send(sender, item, shared) && !flush {
        shared.audio_waiting.fetch_sub(1, Ordering::AcqRel);
    }
}

fn read(
    input: &mut ffmpeg::format::context::Input,
    routes: &Routes,
    seeks: &Receiver<f64>,
    shared: &Shared,
) {
    let mut ended = false;
    // Whether the sound was told it ended before the picture.
    let mut audio_done = false;
    while !shared.stop.load(Ordering::Acquire) {
        shared.seek_pending.store(false, Ordering::Release);
        if let Some(at) = seeks.try_iter().last() {
            let stamp = ((at + shared.origin()) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
            if let Err(error) = input.seek(stamp, ..stamp) {
                eprintln!("seek to {at}: {error}");
            }
            let generation = shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
            shared.clock.jump(at);
            ended = false;
            audio_done = false;
            send(&routes.video.1, Item::Flush { generation, at }, shared);
            if let Some((_, sender)) = &routes.audio {
                send_audio(sender, Item::Flush { generation, at }, shared);
            }
        }
        if ended {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        let generation = shared.generation.load(Ordering::Acquire);
        let mut packet = ffmpeg::Packet::empty();
        match packet.read(input) {
            Ok(()) => {
                let stream = packet.stream();
                if stream == routes.video.0 {
                    let mut item = Item::Packet(packet, generation);
                    loop {
                        match routes.video.1.try_send(item) {
                            Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => break,
                            Err(mpsc::TrySendError::Full(back)) => item = back,
                        }
                        // The picture waits on a full queue while the sound
                        // has nothing queued and nothing on its way: the
                        // sound ended (or stops a while) before the picture.
                        // Ended, it hands the clock to the wall.
                        if let Some((_, sender)) = &routes.audio
                            && !audio_done
                            && shared.audio_waiting.load(Ordering::Acquire) == 0
                            && shared.clock.queued().is_some_and(|queued| queued <= 0.)
                            && !shared.clock.is_paused()
                        {
                            audio_done = true;
                            send_audio(sender, Item::End(generation), shared);
                        }
                        if shared.stop.load(Ordering::Acquire)
                            || shared.seek_pending.load(Ordering::Acquire)
                        {
                            break;
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                } else if let Some((index, sender)) = &routes.audio
                    && stream == *index
                {
                    audio_done = false;
                    send_audio(sender, Item::Packet(packet, generation), shared);
                } else if routes.subtitles == Some(stream)
                    && let Some(subtitles) = lock(&shared.subtitles).as_mut()
                {
                    subtitles.feed(&packet, shared.origin());
                }
            },
            Err(ffmpeg::Error::Eof) => {
                ended = true;
                send(&routes.video.1, Item::End(generation), shared);
                if let Some((_, sender)) = &routes.audio {
                    send_audio(sender, Item::End(generation), shared);
                }
            },
            Err(error) => {
                shared.fail(format!("reading: {error}"));
                ended = true;
            },
        }
    }
}
