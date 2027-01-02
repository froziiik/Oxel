//! Plays a file on a thread of its own, and keeps its pictures with its sound.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use image::Frame;
use rodio::{OutputStream, OutputStreamHandle, Sink};

use crate::{clamp_volume, picture::Video, sound::Sound, source::MediaSource};

/// How often the time on screen moves while no picture does.
const TICK: Duration = Duration::from_millis(200);
/// Sound that doesn't move for this long has lost its device, such as headphones that were pulled out.
const STALLED: Duration = Duration::from_secs(2);
/// Pictures that are over for longer than this aren't shown, so that slow decoding doesn't fall ever further behind.
const LATE: Duration = Duration::from_millis(80);

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerState {
    Loading,
    Ready {
        playing: bool,
        position: Duration,
        /// Zero if the file doesn't say.
        duration: Duration,
        has_video: bool,
        has_audio: bool,
        muted: bool,
        volume: f32,
        ended: bool,
    },
    Failed(String),
}

/// What the user wants.
struct Wishes {
    stop: bool,
    playing: bool,
    muted: bool,
    volume: f32,
    seek: Option<Duration>,
    /// Something above changed since the thread looked.
    new: bool,
}

struct Shared {
    wishes: Mutex<Wishes>,
    changed: Condvar,
    state: Mutex<PlayerState>,
    frame: Mutex<Option<Frame>>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says that there is a new picture or state.
pub type WakeReceiver = async_channel::Receiver<()>;

/// Dropping it ends the thread and the sound, and deletes what was loaded.
pub struct MediaPlayer(Arc<Shared>);

impl MediaPlayer {
    /// Loads and plays `url`, which starts with `file://` or `https://`. `None` for others.
    pub fn open(url: &str) -> Option<(Self, WakeReceiver)> {
        if !url.starts_with("https://") && !url.starts_with("file://") {
            return None;
        }
        let url = url.to_owned();
        let source = move |shared: &Shared| MediaSource::open(&url, None, || lock(&shared.wishes).stop);
        Self::start(source, || OutputStream::try_default().ok())
    }

    fn start(
        source: impl FnOnce(&Shared) -> Result<MediaSource, String> + Send + 'static,
        device: fn() -> Option<Device>,
    ) -> Option<(Self, WakeReceiver)> {
        let (wake, woken) = async_channel::bounded(1);
        let wishes = Wishes { stop: false, playing: true, muted: false, volume: 1., seek: None, new: false };
        let shared = Arc::new(Shared {
            wishes: Mutex::new(wishes),
            changed: Condvar::new(),
            state: Mutex::new(PlayerState::Loading),
            frame: Mutex::new(None),
        });
        let for_thread = shared.clone();
        let run = move || {
            let shared = for_thread;
            let played = report::crash::try_decode(|| play(source(&shared)?, device, &shared, &wake));
            if let Err(why) = played.unwrap_or_else(|| Err("it is damaged".into()))
                && !lock(&shared.wishes).stop
            {
                *lock(&shared.state) = PlayerState::Failed(why);
                let _ = wake.try_send(());
            }
        };
        thread::Builder::new().name("oxel-media".into()).spawn(run).ok()?;
        Some((Self(shared), woken))
    }

    pub fn state(&self) -> PlayerState {
        lock(&self.0.state).clone()
    }

    /// The newest picture, if one came since the last call. Blue comes first in it, as GPUI wants.
    pub fn take_frame(&self) -> Option<Frame> {
        lock(&self.0.frame).take()
    }

    fn wish(&self, change: impl FnOnce(&mut Wishes)) {
        let mut wishes = lock(&self.0.wishes);
        change(&mut wishes);
        wishes.new = true;
        drop(wishes);
        self.0.changed.notify_one();
    }

    pub fn toggle_play(&self) {
        self.wish(|wishes| wishes.playing = !wishes.playing);
    }

    pub fn seek(&self, position: Duration) {
        self.wish(|wishes| wishes.seek = Some(position));
    }

    pub fn set_volume(&self, volume: f32) {
        self.wish(|wishes| {
            wishes.volume = clamp_volume(volume);
            wishes.muted &= wishes.volume == 0.;
        });
    }

    pub fn toggle_mute(&self) {
        self.wish(|wishes| wishes.muted = !wishes.muted);
    }
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        self.wish(|wishes| wishes.stop = true);
    }
}

/// Where sound goes. It falls silent when this is dropped.
type Device = (OutputStream, OutputStreamHandle);

/// The sound of the file from `from` on.
struct Playing {
    sink: Sink,
    from: Duration,
}

/// The time in the file. The sound leads, because a gap in it is heard, while nobody sees a picture that is a little late.
struct Clock {
    path: PathBuf,
    device: Option<Device>,
    sound: Option<Playing>,
    running: bool,
    volume: f32,
    /// The time that was last known, and when that was.
    at: Duration,
    since: Instant,
}

impl Clock {
    fn now(&mut self) -> Duration {
        if !self.running {
            return self.at;
        }
        if let Some(sound) = self.sound.as_ref().filter(|sound| !sound.sink.empty()) {
            let heard = sound.from + sound.sink.get_pos();
            if heard > self.at {
                (self.at, self.since) = (heard, Instant::now());
            }
            if self.since.elapsed() < STALLED {
                return self.at;
            }
            (self.sound, self.device) = (None, None);
            self.since = Instant::now();
        }
        self.at + self.since.elapsed()
    }

    fn run(&mut self, running: bool) {
        self.at = self.now();
        self.since = Instant::now();
        self.running = running;
        if let Some(sound) = &self.sound {
            if running { sound.sink.play() } else { sound.sink.pause() }
        }
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
        if let Some(sound) = &self.sound {
            sound.sink.set_volume(volume);
        }
    }

    /// Whether `sound` can be heard.
    fn go_to(&mut self, at: Duration, sound: Option<Sound>) -> bool {
        // The old one ends with its sink.
        self.sound = None;
        let sink = self.device.as_ref().zip(sound).and_then(|((_, handle), sound)| {
            let sink = Sink::try_new(handle).ok()?;
            sink.set_volume(self.volume);
            if !self.running {
                sink.pause();
            }
            sink.append(sound);
            Some(sink)
        });
        self.sound = sink.map(|sink| Playing { sink, from: at });
        (self.at, self.since) = (at, Instant::now());
        self.sound.is_some()
    }

    fn seek(&mut self, at: Duration) {
        let sound = self.device.is_some().then(|| Sound::open(&self.path, at)).flatten();
        self.go_to(at, sound);
    }
}

/// What is on screen.
struct Screen<'a> {
    shared: &'a Shared,
    wake: &'a async_channel::Sender<()>,
    duration: Duration,
    has_video: bool,
    has_audio: bool,
    muted: bool,
    volume: f32,
}

impl Screen<'_> {
    fn show(&self, clock: &mut Clock, ended: bool, frame: Option<Frame>) {
        if frame.is_some() {
            *lock(&self.shared.frame) = frame;
        }
        let now = clock.now();
        *lock(&self.shared.state) = PlayerState::Ready {
            playing: clock.running,
            position: if self.duration.is_zero() { now } else { now.min(self.duration) },
            duration: self.duration,
            has_video: self.has_video,
            has_audio: self.has_audio,
            muted: self.muted,
            volume: self.volume,
            ended,
        };
        let _ = self.wake.try_send(());
    }
}

fn play(
    source: MediaSource,
    open_device: fn() -> Option<Device>,
    shared: &Shared,
    wake: &async_channel::Sender<()>,
) -> Result<(), String> {
    let path: &Path = source.path();
    let sound = Sound::open(path, Duration::ZERO);
    let mut video = Video::open(path);
    let first = video.as_mut().ok().and_then(|video| video.next(Duration::ZERO));
    let mut video = match (video, &first, &sound) {
        (Ok(video), Some(_), _) => Some(video),
        (_, _, Some(_)) => None,
        (Ok(_), None, None) => return Err("its pictures can't be decoded".into()),
        (Err(why), ..) => return Err(why),
    };
    let device = sound.is_some().then(open_device).flatten();
    if video.is_none() && device.is_none() {
        return Err("no device for sound was found".into());
    }
    let length = sound.as_ref().and_then(|sound| sound.duration).unwrap_or_default();
    let mut clock = Clock {
        path: path.to_owned(),
        device,
        sound: None,
        running: true,
        volume: 1.,
        at: Duration::ZERO,
        since: Instant::now(),
    };
    let has_audio = clock.go_to(Duration::ZERO, sound);
    let mut screen = Screen {
        shared,
        wake,
        duration: video.as_ref().map_or(length, |video| video.duration.max(length)),
        has_video: video.is_some(),
        has_audio,
        muted: false,
        volume: 1.,
    };
    screen.show(&mut clock, false, first.map(|(_, frame)| frame));
    let mut waiting = video.as_mut().and_then(|video| video.next(Duration::ZERO));
    let mut ended = false;

    loop {
        // What the user wants comes first.
        let (playing, seek) = {
            let mut wishes = lock(&shared.wishes);
            if wishes.stop {
                return Ok(());
            }
            wishes.new = false;
            (screen.muted, screen.volume) = (wishes.muted, wishes.volume);
            (wishes.playing, wishes.seek.take())
        };
        let volume = if screen.muted { 0. } else { screen.volume };
        if clock.volume != volume {
            clock.set_volume(volume);
            screen.show(&mut clock, ended, None);
        }
        let again = ended && playing;
        if let Some(to) = seek.or(again.then_some(Duration::ZERO)) {
            let to = if screen.duration.is_zero() { to } else { to.min(screen.duration) };
            // Finding a picture takes a while, and the sound waits for it.
            let found = video.as_mut().and_then(|video| video.seek(to));
            waiting = video.as_mut().and_then(|video| video.next(to));
            clock.seek(to);
            ended = false;
            screen.show(&mut clock, ended, found.map(|(_, frame)| frame));
        }
        if clock.running != playing {
            clock.run(playing);
            screen.show(&mut clock, ended, None);
        }

        let now = clock.now();
        let mut pause = TICK;
        if !playing {
            pause = Duration::MAX;
        } else if let Some((time, frame)) = waiting.take() {
            if time <= now {
                screen.show(&mut clock, ended, Some(frame));
                let late = clock.now().saturating_sub(LATE);
                waiting = video.as_mut().and_then(|video| video.next(late));
                continue;
            }
            pause = (time - now).min(TICK);
            waiting = Some((time, frame));
        } else {
            // The sound can go on after the last picture, and the last picture can stay.
            let silent = clock.sound.as_ref().is_none_or(|sound| sound.sink.empty());
            if silent && now >= screen.duration {
                ended = true;
                clock.run(false);
                // Not if the user just paused or moved it.
                let mut wishes = lock(&shared.wishes);
                wishes.playing &= wishes.new;
                drop(wishes);
                screen.show(&mut clock, ended, None);
                continue;
            }
        }
        if pause == TICK {
            screen.show(&mut clock, ended, None);
        }
        let wishes = lock(&shared.wishes);
        if wishes.new {
            continue;
        }
        if pause == Duration::MAX {
            drop(shared.changed.wait_while(wishes, |wishes| !wishes.new));
        } else {
            drop(shared.changed.wait_timeout(wishes, pause));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip;

    /// Plays without a sound card, as on CI.
    fn silent(name: &'static str) -> (MediaPlayer, WakeReceiver) {
        MediaPlayer::start(move |_| Ok(MediaSource::Local(clip(name))), || None).unwrap()
    }

    fn until(player: &MediaPlayer, woken: &WakeReceiver, fits: impl Fn(&PlayerState) -> bool) -> PlayerState {
        loop {
            let state = player.state();
            if fits(&state) {
                return state;
            }
            assert!(!matches!(state, PlayerState::Failed(_)), "{state:?}");
            woken.recv_blocking().unwrap();
        }
    }

    fn position(state: &PlayerState) -> Duration {
        let PlayerState::Ready { position, .. } = state else { panic!("{state:?}") };
        *position
    }

    #[test]
    fn a_video_with_sound_plays_to_its_end_and_again() {
        for name in ["clip.mp4", "quicktime.mov", "fragments.mp4", "long-sound.mp4"] {
            let started = Instant::now();
            let (player, woken) = silent(name);
            until(&player, &woken, |state| matches!(state, PlayerState::Ready { playing: true, has_video: true, .. }));
            assert!(player.take_frame().is_some(), "{name}");
            let end = until(&player, &woken, |state| matches!(state, PlayerState::Ready { ended: true, .. }));
            // In one of them the sound goes on after the last picture.
            assert!(started.elapsed() >= Duration::from_millis(950), "{name} ended after {:?}", started.elapsed());
            let PlayerState::Ready { playing, position, duration, .. } = end else { unreachable!() };
            assert!(!playing && position == duration, "{name}: {end:?}");
            player.toggle_play();
            until(&player, &woken, |state| matches!(state, PlayerState::Ready { playing: true, ended: false, .. }));
        }
    }

    #[test]
    fn it_stays_where_it_is_paused_and_goes_where_it_is_sent() {
        let (player, woken) = silent("clip.mp4");
        until(&player, &woken, |state| *state != PlayerState::Loading);
        player.toggle_play();
        let paused = until(&player, &woken, |state| matches!(state, PlayerState::Ready { playing: false, .. }));
        thread::sleep(Duration::from_millis(150));
        assert_eq!(position(&player.state()), position(&paused));
        player.take_frame();
        player.seek(Duration::from_millis(600));
        until(&player, &woken, |state| position(state) == Duration::from_millis(600));
        assert!(player.take_frame().is_some());
        player.set_volume(0.5);
        player.toggle_mute();
        until(&player, &woken, |state| matches!(state, PlayerState::Ready { muted: true, playing: false, .. }));
    }

    #[test]
    fn closing_it_ends_the_thread_and_removes_the_download() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::copy(clip("clip.mp4"), file.path()).unwrap();
        let path = file.path().to_owned();
        let (player, woken) = MediaPlayer::start(move |_| Ok(MediaSource::Temp(file)), || None).unwrap();
        until(&player, &woken, |state| *state != PlayerState::Loading);
        drop(player);
        while woken.recv_blocking().is_ok() {}
        assert!(!path.exists());
    }

    #[test]
    fn what_goes_wrong_is_said() {
        let why = |player: Option<(MediaPlayer, WakeReceiver)>| {
            let (player, woken) = player.unwrap();
            woken.recv_blocking().unwrap();
            let PlayerState::Failed(why) = player.state() else { panic!("{:?}", player.state()) };
            why
        };
        assert!(why(MediaPlayer::start(|_| panic!("decoder"), || None)).contains("damaged"));
        assert!(why(Some(silent("sound.m4a"))).contains("device"));
        assert!(MediaPlayer::open("http://example.com/a.mp4").is_none());
    }
}
