//! Какие агенты сейчас работают. Общая логика для всех платформ.

use crate::message::Message;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    time::{Duration, Instant},
};

/// Сессия `demo-<имя>` зовёт гостя наверняка: `brainrot demo chewbacca`.
pub const DEMO: &str = "demo";
/// Страховка от сессий, которые умерли, не прислав Stop.
const SESSION_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Отметки прерывания в журналах Claude Code и Codex.
const INTERRUPTED: [&[u8]; 2] = [br#""text":"[Request interrupted by user"#, br#""type":"turn_aborted""#];

/// `H` — окно агента там, где плеер умеет за ним следить.
pub struct Sessions<H>(Vec<Session<H>>);

struct Session<H> {
    id: String,
    transcript: String,
    /// Сколько байт журнала уже просмотрено.
    offset: u64,
    host: H,
    working: bool,
    last_event: Instant,
}

impl<H: Copy> Sessions<H> {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    /// Учитывает команду; `true`, если началась новая задача.
    pub fn receive(&mut self, message: &Message, host: impl FnOnce() -> H) -> bool {
        let known = self.0.iter().position(|s| s.id == message.session);
        match (message.verb.as_str(), known) {
            ("start", _) => {
                if let Some(i) = known {
                    self.0.remove(i);
                }
                self.0.push(Session {
                    id: message.session.clone(),
                    offset: std::fs::metadata(&message.transcript).map_or(0, |m| m.len()),
                    transcript: message.transcript.clone(),
                    host: host(),
                    working: true,
                    last_event: Instant::now(),
                });
                return true;
            }
            // Только для знакомых сессий: фоновый субагент может закончить инструмент уже после Stop.
            ("resume" | "wait", Some(i)) => {
                self.0[i].working = message.verb == "resume";
                self.0[i].last_event = Instant::now();
            }
            ("stop", Some(i)) => {
                self.0.remove(i);
            }
            ("quit", _) => self.0.clear(),
            _ => {}
        }
        false
    }

    /// Забывает законченные. При Esc хук Stop не вызывается, но в журнале появляется отметка.
    pub fn sweep(&mut self, alive: impl Fn(&H) -> bool) {
        self.0.retain_mut(|s| s.last_event.elapsed() < SESSION_TIMEOUT && alive(&s.host) && !s.interrupted());
    }

    /// Окно работающего агента; если их несколько — того, кому задачу дали последней.
    pub fn working(&self) -> Option<H> {
        self.0.iter().rev().find(|s| s.working).map(|s| s.host)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Демо закрывается совсем: следующей задачи у него не будет.
    pub fn end_demo(&mut self) {
        self.0.retain(|s| !s.id.starts_with(DEMO));
    }
}

impl<H> Session<H> {
    fn interrupted(&mut self) -> bool {
        let Ok(mut file) = File::open(&self.transcript) else { return false };
        let mut new = Vec::new();
        if file.seek(SeekFrom::Start(self.offset)).is_err() || file.read_to_end(&mut new).is_err() {
            return false;
        }
        // Недописанную строку перечитаем в следующий раз.
        let complete = new.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        if complete > 0 {
            self.offset += complete as u64;
            self.last_event = Instant::now();
        }
        // В выводе инструментов кавычки экранированы, поэтому цитата отметки не сработает.
        INTERRUPTED.iter().any(|mark| new[..complete].windows(mark.len()).any(|part| part == *mark))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn notices_only_new_real_interrupts() {
        let path = std::env::temp_dir().join(format!("brainrot-{}.jsonl", std::process::id()));
        let mut file = File::create(&path).unwrap();
        let real = r#"{"content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}"#;
        writeln!(file, "{real}").unwrap();
        let mut session = Session {
            id: "s".into(),
            transcript: path.to_string_lossy().into(),
            offset: std::fs::metadata(&path).unwrap().len(),
            host: (),
            working: true,
            last_event: Instant::now(),
        };
        assert!(!session.interrupted(), "старая отметка");
        writeln!(file, r#"{{"out":"\"text\":\"[Request interrupted by user]\""}}"#).unwrap();
        assert!(!session.interrupted(), "цитата");
        write!(file, "{real}").unwrap();
        assert!(!session.interrupted(), "строка не дописана");
        writeln!(file).unwrap();
        assert!(session.interrupted());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn follows_agent_lifecycle() {
        let mut sessions = Sessions::new();
        let mut on = |verb: &str, id: &str| {
            sessions.receive(&Message::new(verb, id, ""), || id.len());
            (sessions.working(), sessions.is_empty())
        };
        assert_eq!(on("resume", "a"), (None, true), "незнакомая сессия");
        assert_eq!(on("start", "a"), (Some(1), false));
        assert_eq!(on("wait", "a"), (None, false));
        assert_eq!(on("resume", "a"), (Some(1), false));
        assert_eq!(on("start", "bb"), (Some(2), false));
        assert_eq!(on("stop", "bb"), (Some(1), false));
        assert_eq!(on("quit", ""), (None, true));
    }
}
