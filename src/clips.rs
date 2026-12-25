//! Библиотека роликов: где искать, как добавить, в каком порядке показывать.

use crate::{
    config::{Result, home},
    sessions::DEMO,
};
use std::{
    fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const EXTENSIONS: [&str; 6] = ["mp4", "m4v", "mov", "webm", "mkv", "avi"];
/// По хештегам игр попадаются люди в реале, поэтому геймплей ищем обычным поиском.
const DEFAULT_TOPICS: [&str; 6] = [
    "ytsearch8:subway surfers gameplay vertical no copyright",
    "ytsearch8:minecraft parkour gameplay vertical no copyright",
    "soap cutting",
    "carpet cleaning",
    "hydraulic press",
    "funny animals",
];

const GUEST_PERCENT: u64 = 5;
/// Такое в подборки не берём. Действует на темы и поиск; прямую ссылку человек выбрал сам.
const BANNED: &str = "казино|casino|букмекер|ставки на спорт|фрибет|1x_?bet|1хбет|mostbet|melbet|winline|фонбет|[мm][еe][лl][лl][сs][тt][рr]|онлайн.?слоты|наркот|свастик|onlyfans|скример|хоррор|ужастик|фильмы? ужасов|жутк|jump.?scare|screamer|horror|scary|creepy|granny|fnaf";

fn user_dir() -> PathBuf {
    home().join("clips")
}

/// Свои ролики вытесняют встроенные, как только их хватает на все слоты.
pub fn library(slots: usize) -> Vec<PathBuf> {
    let mut found = list(&user_dir());
    if found.len() < slots
        && let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe.parent().and_then(Path::parent)
    {
        found.extend(list(&root.join("clips")));
    }
    found
}

/// Гости (Чубака, котокролик), которые иногда заглядывают и рассыпаются, как от щелчка Таноса.
/// На Windows это картинка `.rgba`, её оживляет плеер; для mpv эффект записан в ролик `.mp4`.
/// Оба файла делает `scripts/guest.py`.
pub struct Guests(Vec<PathBuf>);

impl Guests {
    pub fn load() -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        Self(exe.parent().and_then(Path::parent).map(|root| guests_in(&root.join("special"))).unwrap_or_default())
    }

    /// Кого просили позвать в `brainrot demo <имя>`.
    pub fn requested(&self, session: &str) -> Option<PathBuf> {
        let name = session.strip_prefix(DEMO)?.strip_prefix('-')?;
        self.0.iter().find(|path| path.file_stem().is_some_and(|stem| stem == name)).cloned()
    }

    /// Бросок после закончившегося ролика: у каждого гостя свои 5%.
    pub fn roll(&self, random: &mut Shuffle) -> Option<PathBuf> {
        let lucky: Vec<_> = self.0.iter().filter(|_| random.chance(GUEST_PERCENT)).collect();
        let index = random.random() as usize % lucky.len().max(1);
        lucky.get(index).map(|path| path.to_path_buf())
    }
}

fn guests_in(dir: &Path) -> Vec<PathBuf> {
    let kind = if cfg!(windows) { "rgba" } else { "mp4" };
    let entries = fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    entries.filter(|path| path.extension().is_some_and(|e| e == kind)).collect()
}

fn list(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).filter(|path| is_video(path)).collect()
}

fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn add(items: &[&str]) -> Result<()> {
    let dir = user_dir();
    fs::create_dir_all(&dir)?;
    let before = list(&dir).len();
    let mut failed = false;
    for item in if items.is_empty() { &DEFAULT_TOPICS[..] } else { items } {
        let path = Path::new(item);
        if path.is_file() {
            if !is_video(path) {
                return Err(format!("это не видео: {item}").into());
            }
            let target = dir.join(path.file_name().unwrap_or_default());
            if path.canonicalize().ok() != target.canonicalize().ok() {
                fs::copy(path, target)?;
            }
        } else {
            println!("== {item}");
            failed |= !download(item, &dir)?;
        }
    }
    let mut fragmented: Vec<_> = list(&dir).into_iter().filter(|path| is_fragmented(path).unwrap_or(false)).collect();
    fragmented.retain(|path| !remux(path));
    if cfg!(windows) && !fragmented.is_empty() {
        println!("Роликов в тяжёлом для Windows формате: {}. Поставь ffmpeg и повтори, иначе они", fragmented.len());
        println!("будут занимать целое ядро процессора: https://ffmpeg.org/download.html");
    }
    let all = list(&dir).len();
    println!("Новых роликов: {}, всего своих: {all}. Папка: {}", all.saturating_sub(before), dir.display());
    if failed && all == before {
        return Err("ничего не скачалось; попробуй обновить yt-dlp или дать другую ссылку".into());
    }
    Ok(())
}

fn download(item: &str, dir: &Path) -> Result<bool> {
    let mut command = Command::new("yt-dlp");
    // H.264 одним файлом: Windows играет его из коробки, ffmpeg не нужен.
    command
        .args(["-f", "18/b[vcodec^=avc1][height<=1280]/b[vcodec^=h264][height<=1920]/bv[vcodec^=avc1][height<=900]"])
        .args(["--max-filesize", "80M", "--restrict-filenames", "--no-mtime", "--ignore-errors", "--no-warnings"])
        .args(["--quiet", "--progress", "-o", "%(id)s.%(ext)s", "-P"])
        .arg(dir);
    let target = if item.starts_with("https://") || item.starts_with("http://") {
        command.args(["--playlist-items", "1:10"]);
        item.to_string()
    } else if item.starts_with("ytsearch") {
        command.args(["--match-filters", &format!("aspect_ratio<1 & duration<1200 & {}", clean())]);
        item.to_string()
    } else {
        command.args(["--playlist-items", "1:5", "--match-filters", &clean()]);
        shorts_url(item)
    };
    let status = command.arg("--").arg(target).status().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "для скачивания нужен yt-dlp: https://github.com/yt-dlp/yt-dlp#installation".to_string(),
        _ => error.to_string(),
    })?;
    Ok(status.success())
}

/// Условие yt-dlp: в названии и описании нет запрещённых тем.
fn clean() -> String {
    format!("title!~=?'(?i){BANNED}' & description!~=?'(?i){BANNED}'")
}

/// YouTube отдаёт фрагментированный MP4 (блоки `moof`), на котором Media Foundation
/// постоянно грузит целое ядро, даже на паузе.
fn is_fragmented(path: &Path) -> io::Result<bool> {
    let mut file = fs::File::open(path)?;
    let mut header = [0u8; 16];
    loop {
        match file.read_exact(&mut header[..8]) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            other => other?,
        }
        if &header[4..8] == b"moof" {
            return Ok(true);
        }
        let mut size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as u64;
        let mut read = 8;
        if size == 1 {
            file.read_exact(&mut header[8..])?;
            size = u64::from_be_bytes(header[8..].try_into().unwrap_or_default());
            read = 16;
        }
        // 0 — блок до конца файла; меньше заголовка — это не MP4.
        let Some(skip) = size.checked_sub(read).filter(|skip| *skip <= i64::MAX as u64) else { return Ok(false) };
        file.seek(io::SeekFrom::Current(skip as i64))?;
    }
}

/// Перекладывает потоки в обычный MP4 без перекодирования.
fn remux(path: &Path) -> bool {
    let temporary = path.with_extension("part");
    let done = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-i"])
        .arg(path)
        .args(["-c", "copy", "-movflags", "+faststart", "-f", "mp4"])
        .arg(&temporary)
        .status()
        .is_ok_and(|status| status.success())
        && fs::rename(&temporary, path).is_ok();
    if !done {
        let _ = fs::remove_file(temporary);
    }
    done
}

/// Тема → страница хештега YouTube Shorts: там сразу короткие вертикальные ролики.
fn shorts_url(topic: &str) -> String {
    let tag: String = topic.chars().filter(|c| c.is_alphanumeric()).collect();
    format!("https://www.youtube.com/hashtag/{}/shorts", tag.to_lowercase())
}

/// Перемешанная очередь без повторов, пока не покажет всё.
pub struct Shuffle {
    clips: Vec<PathBuf>,
    queue: Vec<PathBuf>,
    random: u64,
}

impl Shuffle {
    pub fn new(clips: Vec<PathBuf>) -> Self {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        Self::with_seed(clips, time)
    }

    fn with_seed(clips: Vec<PathBuf>, seed: u64) -> Self {
        Self { clips, queue: Vec::new(), random: seed | 1 }
    }

    /// Выпадает ли событие с вероятностью `percent`.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.random() % 100 < percent
    }

    pub fn len(&self) -> usize {
        self.clips.len()
    }

    /// xorshift64: криптостойкость здесь не нужна, лишняя зависимость тоже.
    pub fn random(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }

    /// Следующий ролик, по возможности не из `busy` (то, что уже на экране).
    pub fn next(&mut self, busy: &[PathBuf]) -> Option<PathBuf> {
        for _ in 0..2 {
            if let Some(i) = self.queue.iter().rposition(|clip| !busy.contains(clip)) {
                return Some(self.queue.remove(i));
            }
            self.queue = self.clips.clone();
            for i in (1..self.queue.len()).rev() {
                let j = self.random() as usize % (i + 1);
                self.queue.swap(i, j);
            }
        }
        self.queue.pop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| PathBuf::from(format!("{i}.mp4"))).collect()
    }

    #[test]
    fn shows_everything_before_repeating() {
        let mut shuffle = Shuffle::new(paths(8));
        let mut seen: Vec<_> = (0..8).map(|_| shuffle.next(&[]).unwrap()).collect();
        seen.sort();
        assert_eq!(seen, paths(8));
    }

    #[test]
    fn avoids_clips_on_screen_when_possible() {
        let mut shuffle = Shuffle::new(paths(4));
        for _ in 0..50 {
            assert_eq!(shuffle.next(&paths(3)).unwrap(), PathBuf::from("3.mp4"));
        }
        assert!(Shuffle::new(paths(1)).next(&paths(1)).is_some());
        assert!(Shuffle::new(vec![]).next(&[]).is_none());
    }

    #[test]
    fn chance_is_fair_for_the_first_roll_of_a_new_player() {
        // Плеер стартует заново на каждую задачу, поэтому важен именно первый бросок.
        let start = 1_798_000_000_000_000_000;
        let hits = (0..20_000).filter(|i| Shuffle::with_seed(vec![], start + i * 7_300_100).chance(5)).count();
        assert!((800..1200).contains(&hits), "{hits} из 20000");
    }

    #[test]
    fn guests_come_by_name_or_by_luck() {
        let guests = Guests(vec!["special/chewbacca.mp4".into(), "special/catbunny.mp4".into()]);
        assert_eq!(guests.requested("demo-catbunny"), Some("special/catbunny.mp4".into()));
        assert_eq!(guests.requested("demo"), None);
        assert_eq!(guests.requested("catbunny"), None);
        let mut random = Shuffle::with_seed(vec![], 12345);
        let came: Vec<_> = (0..20_000).filter_map(|_| guests.roll(&mut random)).collect();
        for guest in &guests.0 {
            let times = came.iter().filter(|path| *path == guest).count();
            assert!((800..1150).contains(&times), "{guest:?}: {times}");
        }
        assert_eq!(Guests(vec![]).roll(&mut random), None);
    }

    #[test]
    fn topic_becomes_hashtag() {
        assert_eq!(shorts_url("#Soap Cutting"), "https://www.youtube.com/hashtag/soapcutting/shorts");
    }

    #[test]
    fn detects_fragmented_mp4() {
        let path = std::env::temp_dir().join(format!("brainrot-{}.bin", std::process::id()));
        let ftyp = b"\0\0\0\x0cftypdash";
        let large = b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x12xx";
        for (parts, expected) in [
            (vec![&ftyp[..], b"\0\0\0\x08moof"], true),
            (vec![&ftyp[..], &large[..], b"\0\0\0\x08moof"], true),
            (vec![&ftyp[..], b"\0\0\0\x0cmdatmoof"], false),
            (vec![b"\0\0\0\0mdatmoof"], false),
            (vec![b"abc"], false),
        ] {
            fs::write(&path, parts.concat()).unwrap();
            assert_eq!(is_fragmented(&path).unwrap(), expected);
        }
        let _ = fs::remove_file(path);
    }

    #[test]
    fn recognizes_videos() {
        assert!(is_video(Path::new("a.MP4")));
        assert!(!is_video(Path::new("a.mp4.part")));
        assert!(!is_video(Path::new("mp4")));
    }
}
