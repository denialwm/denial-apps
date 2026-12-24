//! Plays alarms, timers and previews.
//!
//! Each sound has a thread that feeds a player program 16 bit stereo through
//! its standard input: Phonewave's `denial-sounds`, which plays at the alarm
//! volume whatever the media volume is, else `pw-play`, else `paplay`, else
//! `aplay`. The tone, its loop and its easing in are made here
//! ([`denial_clock::audio`]), so what rings is the same for every player and
//! has no gap where it goes around.
//!
//! An alarm must ring until it is answered: a player that fails, ends early
//! or stops taking sound is replaced by the next one, soon at first and
//! never in a busy loop.

use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use denial_clock::audio::{Loop, PREVIEW, preview_gain, ringing_gain};
use denial_clock::model::AlarmTone;
use denial_sounds::player::Role;
use denial_sounds::settings::Volume;

/// How soon a stop is noticed.
const NOTICE: Duration = Duration::from_millis(30);
/// The wait before a player is replaced: doubled each time up to the
/// longest, and short again after one that played for a while.
const SHORTEST_WAIT: Duration = Duration::from_millis(250);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
const PLAYED_WELL: Duration = Duration::from_secs(10);
/// A player told to end has this long: `denial-sounds` puts the output's
/// volume back first.
const ENDING: Duration = Duration::from_secs(1);
/// A player that takes no sound for this long is stuck.
const STUCK: Duration = Duration::from_secs(5);
/// How far ahead of the clock a player may take sound. One that does not
/// play in real time would otherwise have it as fast as it is made.
const AHEAD: Duration = Duration::from_secs(1);
/// Stereo frames made at a time.
const FRAMES: usize = 2_048;

/// Makes the command of a player for raw sound of a sample rate.
type Player = fn(u32) -> Command;

/// Follows the alarm volume itself.
fn denial_sounds(rate: u32) -> Command {
    let mut command = Command::new("denial-sounds");
    command.args(["pipe", "alarm", &rate.to_string()]);
    command
}

/// The alarm volume as a linear amplitude, which is its cube. The players
/// below have it from their start on, and under the media volume.
fn amplitude() -> f64 {
    Volume::of(Role::Alarm).read().powi(3)
}

fn pw_play(rate: u32) -> Command {
    let mut command = Command::new("pw-play");
    // It reads the volume with the locale's decimal separator.
    command.env("LC_ALL", "C");
    command.arg(format!("--volume={:.4}", amplitude()));
    command.args(["--media-role=Alarm", "--raw"]);
    command.args(["--format=s16", "--channels=2"]);
    command.arg(format!("--rate={rate}")).arg("-");
    command
}

fn paplay(rate: u32) -> Command {
    let mut command = Command::new("paplay");
    // PulseAudio's own volume, which is cubic as the setting is.
    let volume = (Volume::of(Role::Alarm).read() * 65_536.0) as u32;
    command.arg(format!("--volume={volume}"));
    command.args(["--property=media.role=alarm", "--client-name=Clock"]);
    command.args(["--raw", "--format=s16le", "--channels=2"]);
    command.arg(format!("--rate={rate}"));
    command
}

fn aplay(rate: u32) -> Command {
    let mut command = Command::new("aplay");
    command.args(["-q", "-t", "raw", "-f", "S16_LE", "-c", "2"]);
    command.args(["-r", &rate.to_string(), "-"]);
    command
}

/// The sound playing now, if any.
pub struct Playback {
    players: &'static [Player],
    playing: Option<Arc<AtomicBool>>,
}

impl Default for Playback {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Playback {
    pub fn new() -> Self {
        Self::with(&[denial_sounds, pw_play, paplay, aplay])
    }

    fn with(players: &'static [Player]) -> Self {
        Self {
            players,
            playing: None,
        }
    }

    /// Ends the sound playing.
    pub fn stop(&mut self) {
        if let Some(stopped) = self.playing.take() {
            stopped.store(true, Ordering::Release);
        }
    }

    /// Loops `tone` until it is stopped, easing in if `gradual`.
    pub fn ring(&mut self, tone: AlarmTone, gradual: bool) {
        self.start("alarm", tone, move |sound, players, stopped| {
            let ramp = gradual.then(|| sound.ramp_secs());
            ring(sound, players, stopped, |at| ringing_gain(at, ramp));
        });
    }

    /// Plays the first seconds of `tone` once.
    pub fn preview(&mut self, tone: AlarmTone) {
        self.start("preview", tone, |sound, players, stopped| {
            // The next player only if one cannot even start.
            for player in players {
                let feeding = feed(player, sound, stopped, &preview_gain, Some(PREVIEW), &mut 0);
                if !matches!(feeding, Fed::Failed(_)) {
                    return;
                }
            }
        });
    }

    fn start(
        &mut self,
        what: &str,
        tone: AlarmTone,
        play: impl FnOnce(&mut Loop, &[Player], &AtomicBool) + Send + 'static,
    ) {
        self.stop();
        let stopped = Arc::new(AtomicBool::new(false));
        let (players, theirs) = (self.players, Arc::clone(&stopped));
        let started = std::thread::Builder::new()
            .name(format!("clock-{what}"))
            .spawn(move || {
                if let Some(mut sound) = Loop::open(&tone) {
                    play(&mut sound, players, &theirs);
                }
            });
        match started {
            Ok(_) => self.playing = Some(stopped),
            Err(error) => eprintln!("denial-clockd: playing the {what}: {error}"),
        }
    }
}

/// How feeding a player ended.
enum Fed {
    /// Told to stop, or all of it was played.
    Done,
    Failed(io::Error),
}

/// Keeps a player going until told to stop.
fn ring(sound: &mut Loop, players: &[Player], stopped: &AtomicBool, gain: impl Fn(f32) -> f32) {
    // Goes on where the last player ended, the easing in included.
    let mut fed = 0;
    let mut wait = SHORTEST_WAIT;
    for (turn, player) in players.iter().cycle().enumerate() {
        let began = Instant::now();
        let Fed::Failed(error) = feed(player, sound, stopped, &gain, None, &mut fed) else {
            return;
        };
        // One that is not installed costs the alarm no time.
        if error.kind() == io::ErrorKind::NotFound && turn + 1 < players.len() {
            continue;
        }
        if began.elapsed() >= PLAYED_WELL {
            wait = SHORTEST_WAIT;
        }
        eprintln!(
            "denial-clockd: {} stopped while ringing: {error}",
            player(sound.sample_rate()).get_program().display()
        );
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if stopped.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(NOTICE);
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// Starts one player and feeds it `sound` at `gain`, a function of the
/// seconds since the sound began, until told to stop or `length` is played.
/// `fed` counts the frames of all players so far.
fn feed(
    player: &Player,
    sound: &mut Loop,
    stopped: &AtomicBool,
    gain: &impl Fn(f32) -> f32,
    length: Option<Duration>,
    fed: &mut u64,
) -> Fed {
    let rate = sound.sample_rate() as f32;
    let started = player(sound.sample_rate())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match started {
        Ok(child) => Running(child),
        Err(error) => return Fed::Failed(error),
    };
    let Some(mut input) = child.0.stdin.take() else {
        return Fed::Failed(io::Error::other("no standard input"));
    };
    if let Err(error) = never_block(&input) {
        return Fed::Failed(error);
    }
    let began = Instant::now();
    let first = *fed;
    let mut pcm = [0i16; FRAMES * 2];
    let mut bytes = [0u8; FRAMES * 4];
    loop {
        let played = Duration::from_secs_f32((*fed - first) as f32 / rate);
        if length.is_some_and(|length| played >= length) {
            break;
        }
        while played > began.elapsed() + AHEAD {
            if stopped.load(Ordering::Acquire) {
                return Fed::Done;
            }
            std::thread::sleep(NOTICE);
        }
        sound.read(&mut pcm);
        for (i, (sample, out)) in pcm.iter().zip(bytes.chunks_exact_mut(2)).enumerate() {
            let at = (*fed + i as u64 / 2) as f32 / rate;
            let scaled = (f32::from(*sample) * gain(at)).round() as i16;
            out.copy_from_slice(&scaled.to_le_bytes());
        }
        match write(&mut input, &bytes, stopped) {
            Ok(true) => *fed += FRAMES as u64,
            Ok(false) => return Fed::Done,
            Err(error) => return Fed::Failed(error),
        }
    }
    // Closed, the player plays what it has and ends.
    drop(input);
    let until = Instant::now() + STUCK;
    while !stopped.load(Ordering::Acquire) && Instant::now() < until {
        if !matches!(child.0.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(NOTICE);
    }
    Fed::Done
}

/// A player, ended and collected when it goes out of scope.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: the child is not collected yet, so the number is its own.
        unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) };
        let until = Instant::now() + ENDING;
        while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn never_block(input: &ChildStdin) -> io::Result<()> {
    let fd = input.as_raw_fd();
    // SAFETY: the descriptor is open, and only its status flags change.
    let done = unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) >= 0
    };
    if done {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Writes all of `bytes` as the player takes them. False when told to stop.
fn write(input: &mut ChildStdin, mut bytes: &[u8], stopped: &AtomicBool) -> io::Result<bool> {
    let mut taken = Instant::now();
    while !bytes.is_empty() {
        if stopped.load(Ordering::Acquire) {
            return Ok(false);
        }
        match input.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => {
                bytes = &bytes[count..];
                taken = Instant::now();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if taken.elapsed() >= STUCK {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "it takes no more sound",
                    ));
                }
                let mut wait = libc::pollfd {
                    fd: input.as_raw_fd(),
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: one valid pollfd for the time of the call. Whatever
                // it returns, the write above says what is the case.
                unsafe { libc::poll(&mut wait, 1, NOTICE.as_millis() as libc::c_int) };
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    // No test plays anything: the players here are shell commands.

    fn shell(script: String) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", &script]);
        command
    }

    fn note(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("clock-playback-{}-{name}", std::process::id()))
    }

    fn wait_for(what: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if what() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn size(path: &PathBuf) -> u64 {
        std::fs::metadata(path).map_or(0, |about| about.len())
    }

    #[test]
    fn rings_all_of_the_tone_until_stopped() {
        fn player(_: u32) -> Command {
            shell(format!("exec cat > '{}'", note("ring").display()))
        }
        let path = note("ring");
        let mut playback = Playback::with(&[player]);
        playback.ring(AlarmTone::default(), false);
        // More than the second it may be ahead: it goes on in real time.
        assert!(wait_for(|| size(&path) > 48_000 * 4 * 3 / 2));
        playback.stop();
        std::thread::sleep(NOTICE * 10);
        let end = size(&path);
        std::thread::sleep(NOTICE * 10);
        assert_eq!(size(&path), end, "it rings on");

        let mut expected = vec![0i16; end as usize / 2];
        Loop::open(&AlarmTone::default())
            .unwrap()
            .read(&mut expected);
        let expected: Vec<u8> = expected.iter().flat_map(|x| x.to_le_bytes()).collect();
        let heard = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(heard == expected[..heard.len()]);
    }

    #[test]
    fn a_player_that_ends_at_once_is_replaced_but_not_in_a_busy_loop() {
        fn fails(_: u32) -> Command {
            shell(format!("echo x >> '{}'", note("fails").display()))
        }
        fn missing(_: u32) -> Command {
            Command::new("/nonexistent/player")
        }
        fn works(_: u32) -> Command {
            shell(format!("exec cat > '{}'", note("works").display()))
        }
        let mut playback = Playback::with(&[fails]);
        playback.ring(AlarmTone::default(), false);
        std::thread::sleep(Duration::from_millis(1_500));
        playback.stop();
        let starts = size(&note("fails")) / 2;
        // At 0, 0.25 and 0.75 seconds; the next is at 1.75.
        assert!((1..=3).contains(&starts), "{starts} starts");

        // The missing one costs nothing.
        playback = Playback::with(&[missing, works]);
        let began = Instant::now();
        playback.ring(AlarmTone::default(), false);
        assert!(wait_for(|| size(&note("works")) > 0));
        assert!(began.elapsed() < SHORTEST_WAIT * 4);
        playback.stop();
        std::thread::sleep(NOTICE * 10);

        playback = Playback::with(&[fails, missing, works]);
        playback.ring(AlarmTone::default(), true);
        assert!(wait_for(|| size(&note("works")) > 48_000));
        playback.stop();
        std::thread::sleep(NOTICE * 10);
        std::fs::remove_file(note("fails")).unwrap();
        std::fs::remove_file(note("works")).unwrap();
    }

    #[test]
    fn a_silent_alarm_starts_no_player() {
        fn player(_: u32) -> Command {
            shell(format!("echo x >> '{}'", note("silent").display()))
        }
        let mut playback = Playback::with(&[player]);
        playback.ring(AlarmTone::Silent, false);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(size(&note("silent")), 0);
    }

    #[test]
    fn a_preview_ends_by_itself() {
        fn player(_: u32) -> Command {
            shell(format!(
                "cat > '{0}'; echo > '{0}.end'",
                note("preview").display()
            ))
        }
        let (path, end) = (note("preview"), note("preview.end"));
        let mut playback = Playback::with(&[player]);
        playback.preview(AlarmTone::default());
        assert!(wait_for(|| end.exists()));
        let bytes = size(&path);
        let wanted = PREVIEW.as_secs() * 48_000 * 4;
        assert!((wanted..wanted + FRAMES as u64 * 4).contains(&bytes));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(end).unwrap();
    }
}
