//! По одному процессу mpv на ролик. Пауза не нужна: пока агент ждёт человека, mpv просто закрыт.

use super::ipc::{send, socket};
use crate::{
    clips::{Guests, Shuffle, library},
    config::{Config, Result, home},
    message::Message,
    sessions::Sessions,
};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::net::UnixListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    thread::sleep,
    time::{Duration, Instant},
};

/// Код выхода mpv по правой кнопке: убрать всё до следующей задачи.
const DISMISS: i32 = 42;
/// Гость уходит сам, когда рассыплется в конце своего ролика (10 с); это страховка.
const GUEST_TIME: Duration = Duration::from_secs(12);
/// mpv печатает это в начале каждого ролика.
const CLIP_STARTED: &str = "brainrot-clip";
const INPUT: &str = "\
MBTN_LEFT playlist-next force
MBTN_LEFT_DBL ignore
MBTN_RIGHT quit 42
MBTN_MID cycle mute
WHEEL_UP add window-scale 0.05
WHEEL_DOWN add window-scale -0.05
";
/// Эти ключи называются по-разному в версиях mpv. В файле незнакомый ключ — предупреждение,
/// а в командной строке mpv из-за него не запустился бы.
const OPTIONS: &str = "\
focus-on=never
focus-on-open=no
";

struct Player {
    config: Config,
    shuffle: Shuffle,
    sessions: Sessions<()>,
    players: Vec<Child>,
    dismissed: bool,
    guests: Guests,
    /// Окно гостя и когда его закрыть.
    guest: Option<(Child, Instant)>,
    /// Сообщения «ролик закончился» от всех mpv.
    ended: Receiver<()>,
    on_end: Sender<()>,
}

pub fn run(first: &Message) -> Result<()> {
    fs::create_dir_all(home())?;
    // Один плеер на пользователя: второй отдаёт сообщение первому и выходит.
    let lock = File::create(home().join("player.lock"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while lock.try_lock().is_err() {
        if send(first) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("другой плеер не отвечает".into());
        }
        sleep(Duration::from_millis(50));
    }

    let config = Config::load();
    let clips = library(config.count);
    if clips.is_empty() {
        return Err("нет роликов; добавь их командой `brainrot add`".into());
    }
    if Command::new("mpv").arg("--version").stdout(Stdio::null()).status().is_err() {
        return Err("нужен mpv: `brew install mpv` или `sudo apt install mpv`".into());
    }
    fs::create_dir_all(mpv_dir())?;
    fs::write(mpv_dir().join("input.conf"), INPUT)?;
    fs::write(mpv_dir().join("mpv.conf"), OPTIONS)?;

    // Замок наш, значит, старый сокет остался от упавшего плеера.
    let _ = fs::remove_file(socket());
    let listener = UnixListener::bind(socket())?;
    listener.set_nonblocking(true)?;

    let (on_end, ended) = channel();
    let mut player = Player {
        config,
        shuffle: Shuffle::new(clips),
        sessions: Sessions::new(),
        players: Vec::new(),
        dismissed: false,
        guests: Guests::load(),
        guest: None,
        ended,
        on_end,
    };
    player.receive(first);
    let mut swept = Instant::now();
    while !player.sessions.is_empty() {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut bytes = Vec::new();
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                if stream.read_to_end(&mut bytes).is_ok()
                    && let Some(message) = Message::decode(&bytes)
                {
                    player.receive(&message);
                    let _ = stream.write_all(b"1");
                }
                continue;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.into()),
        }
        if swept.elapsed() > Duration::from_secs(1) {
            swept = Instant::now();
            player.sessions.sweep(|()| true);
            player.refresh();
        }
    }
    // Сокет убираем до замка: новый плеер создаст свой, и мы его не удалим.
    let _ = fs::remove_file(socket());
    drop(lock);
    Ok(())
}

fn mpv_dir() -> PathBuf {
    home().join("mpv")
}

impl Player {
    fn receive(&mut self, message: &Message) {
        if self.sessions.receive(message, || ()) {
            self.dismissed = false;
        }
        self.refresh();
        if let Some(guest) = self.guests.requested(&message.session)
            && !self.players.is_empty()
        {
            self.call_guest(guest);
        }
    }

    fn refresh(&mut self) {
        let guest = self.guest.iter_mut().map(|(child, _)| child);
        let mut exits = self.players.iter_mut().chain(guest).filter_map(|child| child.try_wait().ok().flatten());
        if exits.any(|status| status.code() == Some(DISMISS)) {
            self.dismissed = true;
            self.sessions.end_demo();
        }
        let show = !self.dismissed && self.sessions.working().is_some();
        if !show {
            self.close();
        } else if self.players.is_empty() {
            let clips: Vec<PathBuf> = (0..self.shuffle.len()).filter_map(|_| self.shuffle.next(&[])).collect();
            for i in 0..self.config.count {
                let place = geometry(i, self.config.count);
                let mut command = mpv(&place, self.config.muted || i != 0);
                command.args(["--loop-playlist=inf", "--length=60", "--prefetch-playlist=yes"]);
                for clip in rotated(&clips, i) {
                    // Длинный геймплей каждый раз начинаем со случайного места.
                    let long = fs::metadata(clip).is_ok_and(|m| m.len() > 20_000_000);
                    let start = if long { self.shuffle.random() % 80 } else { 0 };
                    command.arg("--{").arg(format!("--start={start}%")).arg(clip).arg("--}");
                }
                let Ok(mut child) = command.stdout(Stdio::piped()).spawn() else { continue };
                if let Some(output) = child.stdout.take() {
                    let on_end = self.on_end.clone();
                    std::thread::spawn(move || {
                        let lines = BufReader::new(output).lines().map_while(std::result::Result::ok);
                        // Начало первого ролика — это ещё не конец предыдущего.
                        for _ in lines.filter(|line| line.contains(CLIP_STARTED)).skip(1) {
                            let _ = on_end.send(());
                        }
                    });
                }
                self.players.push(child);
            }
        }
        if self.guest.as_ref().is_some_and(|(_, until)| Instant::now() >= *until) {
            self.dismiss_guest();
        }
        for _ in 0..self.ended.try_iter().count() {
            if show
                && self.guest.is_none()
                && let Some(guest) = self.guests.roll(&mut self.shuffle)
            {
                self.call_guest(guest);
            }
        }
    }

    fn call_guest(&mut self, clip: PathBuf) {
        self.dismiss_guest();
        if let Ok(child) = mpv("20%x36%+50%+50%", true).arg(clip).spawn() {
            self.guest = Some((child, Instant::now() + GUEST_TIME));
        }
    }

    fn dismiss_guest(&mut self) {
        if let Some((mut child, _)) = self.guest.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn close(&mut self) {
        self.dismiss_guest();
        for mut child in self.players.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.close();
    }
}

/// Каждый слот начинает со своего места в очереди, чтобы ролики не совпадали.
fn rotated(clips: &[PathBuf], by: usize) -> impl Iterator<Item = &PathBuf> {
    clips.iter().cycle().skip(by).take(clips.len())
}

fn mpv(geometry: &str, muted: bool) -> Command {
    let mut command = Command::new("mpv");
    let mut config = std::ffi::OsString::from("--config-dir=");
    config.push(mpv_dir());
    command
        .arg(config)
        .arg(format!("--geometry={geometry}"))
        .arg(if muted { "--mute=yes" } else { "--mute=no" })
        .args(["--ontop", "--no-border", "--no-osc", "--osd-level=0", "--input-terminal=no", "--quiet", "--force-window=yes"])
        .args(["--no-keepaspect-window", "--panscan=1", "--hwdec=auto-safe", "--no-input-default-bindings"])
        .arg(format!("--term-playing-msg={CLIP_STARTED}"))
        .args(["--title=Brainrot", "--no-resume-playback", "--stop-screensaver=no"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if std::env::var_os("DISPLAY").is_some() {
        // В Wayland окна нельзя ни разместить, ни держать сверху; через XWayland можно.
        // Просто убрать переменную мало: тогда берётся wayland-0.
        command.env("WAYLAND_DISPLAY", "brainrot-use-x11");
    }
    command
}

/// Ролики стоят у краёв экрана: чётные слева, нечётные справа, снизу вверх.
fn geometry(i: usize, count: usize) -> String {
    let rows = count.div_ceil(2).max(2);
    let height = 92 / rows;
    // 9:16 на экране 16:9.
    let width = height * 81 / 256;
    let side = if i % 2 == 0 { '+' } else { '-' };
    // mpv отсчитывает проценты от свободного места, оставшегося после самого окна.
    let row = i / 2;
    let y = 100 - row * 100 / (rows - 1).max(1);
    let y = 6 + y * 90 / 100;
    format!("{width}%x{height}%{side}10+{y}%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_stand_on_both_sides() {
        let places: Vec<String> = (0..4).map(|i| geometry(i, 4)).collect();
        assert_eq!(places, ["14%x46%+10+96%", "14%x46%-10+96%", "14%x46%+10+6%", "14%x46%-10+6%"]);
    }

    #[test]
    fn slots_start_with_different_clips() {
        let clips: Vec<PathBuf> = ["a", "b", "c"].map(PathBuf::from).to_vec();
        let first: Vec<_> = (0..4).map(|i| rotated(&clips, i).next().unwrap().to_str().unwrap()).collect();
        assert_eq!(first, ["a", "b", "c", "a"]);
        assert_eq!(rotated(&clips, 2).count(), 3);
    }
}
