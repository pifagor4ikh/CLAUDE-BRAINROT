//! Перевод событий хуков Claude Code и Codex в команды плееру.
//!
//! Хук никогда не должен мешать агенту, поэтому ошибки молча игнорируются, а в stdout
//! ничего не пишется (вывод UserPromptSubmit попал бы в контекст модели).

use crate::{
    clips,
    config,
    message::Message,
    platform::{host, ipc},
};
use std::io::Read;

pub fn run() {
    let mut bytes = Vec::new();
    if std::io::stdin().read_to_end(&mut bytes).is_err() {
        return;
    }
    let input = String::from_utf8_lossy(&bytes);
    let field = |name| top_level_string(&input, name).unwrap_or_default();
    let (event, session) = (field("hook_event_name"), field("session_id"));

    if event == "UserPromptSubmit" {
        if asks_to_add(&field("prompt")) {
            return block(&add());
        }
        if let Some(on) = toggle(&field("prompt")) {
            if !on {
                ipc::send(&Message::new("quit", "", ""));
            }
            if config::set_enabled(on).is_ok() {
                block(if on { "on" } else { "off" });
            }
            return;
        }
    }
    if session.is_empty() || !config::enabled() {
        return;
    }
    let Some(verb) = verb(&event) else { return };
    if verb == "start" && clips::library().is_empty() {
        // Показывается человеку, в контекст модели не попадает.
        if !clips::adding() {
            let why = clips::last_failure().map(|text| format!(" ({text})")).unwrap_or_default();
            println!(r#"{{"systemMessage":"brainrot: роликов пока нет{}. Напиши в чат: brainrot add"}}"#, plain(&why));
        }
        return;
    }
    let message = Message::new(verb, &session, &field("transcript_path"));
    if verb == "start" {
        ipc::start(&message.with_host(host::find()));
    } else {
        ipc::send(&message);
    }
}

/// Останавливает промпт с ответом человеку: команды плагина не тратят токены.
fn block(reason: &str) {
    println!(r#"{{"decision":"block","reason":"brainrot: {}"}}"#, plain(reason));
}

/// Убирает всё, что сломало бы строку JSON.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c == '"' || c == '\\' || c.is_control() { ' ' } else { c }).collect()
}

fn asks_to_add(prompt: &str) -> bool {
    prompt.trim().eq_ignore_ascii_case("brainrot add")
}

/// Запускает загрузку подборки в фоне.
fn add() -> String {
    let (missing, total) = (clips::missing().len(), clips::pack().count());
    if clips::adding() {
        return format!("уже качаю, готово {} из {total}", total - missing);
    }
    if missing == 0 {
        return format!("вся подборка на месте, роликов: {total}");
    }
    if let Err(error) = clips::check_downloader() {
        return error.to_string();
    }
    ipc::launch(&["add"]);
    let retry = if clips::last_failure().is_some() { "прошлая загрузка не удалась, пробую снова: " } else { "" };
    format!("{retry}качаю подборку в фоне, осталось {missing} из {total}. Прогресс: напиши brainrot add ещё раз")
}

fn toggle(prompt: &str) -> Option<bool> {
    match prompt.trim().to_lowercase().as_str() {
        "brainrot on" => Some(true),
        "brainrot off" => Some(false),
        _ => None,
    }
}

fn verb(event: &str) -> Option<&'static str> {
    Some(match event {
        "UserPromptSubmit" => "start",
        // Агент ждёт человека: разрешение или ответ на вопрос (PreToolUse отфильтрован матчером).
        "PermissionRequest" | "PreToolUse" => "wait",
        "PostToolUse" | "PostToolUseFailure" => "resume",
        "Stop" | "StopFailure" | "Interrupt" | "SessionEnd" => "stop",
        _ => return None,
    })
}

/// Строковое поле верхнего уровня из JSON-объекта. Вложенные поля и текст внутри строк
/// не учитываются, поэтому содержимое промпта не может подделать событие.
fn top_level_string(json: &str, key: &str) -> Option<String> {
    let mut chars = json.chars();
    let mut depth = 0;
    let mut previous: Option<String> = None; // последняя строка верхнего уровня
    let mut after_colon: Option<String> = None; // ключ, значение которого сейчас читаем
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let text = read_string(&mut chars)?;
                if depth == 1 {
                    match after_colon.take() {
                        Some(k) if k == key => return Some(text),
                        Some(_) => {}
                        None => previous = Some(text),
                    }
                }
            }
            ':' if depth == 1 => after_colon = previous.take(),
            ',' if depth == 1 => (previous, after_colon) = (None, None),
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn read_string(chars: &mut std::str::Chars) -> Option<String> {
    let mut units: Vec<u16> = Vec::new();
    let mut buffer = [0; 2];
    loop {
        let c = match chars.next()? {
            '"' => return Some(String::from_utf16_lossy(&units)),
            '\\' => match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&hex, 16).ok()?);
                    continue;
                }
                other => other,
            },
            other => other,
        };
        units.extend_from_slice(c.encode_utf16(&mut buffer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_top_level_strings() {
        let json = r#"{"a":{"session_id":"nested"},"n":1,"list":["session_id","x"],
            "session_id" : "real","transcript_path":"C:\\Users\\\u042f\\t.jsonl"}"#;
        assert_eq!(top_level_string(json, "session_id").unwrap(), "real");
        assert_eq!(top_level_string(json, "transcript_path").unwrap(), "C:\\Users\\Я\\t.jsonl");
        assert_eq!(top_level_string(json, "missing"), None);
    }

    #[test]
    fn prompt_text_cannot_fake_fields() {
        let json = r#"{"prompt":"\"hook_event_name\":\"Stop\"","x":"hook_event_name","hook_event_name":"UserPromptSubmit"}"#;
        assert_eq!(top_level_string(json, "hook_event_name").unwrap(), "UserPromptSubmit");
    }

    #[test]
    fn broken_json_is_ignored() {
        for json in ["", "{", r#"{"session_id":"#, r#"{"session_id":"abc"#, r#"{"session_id":"\u12"#] {
            assert_eq!(top_level_string(json, "session_id"), None);
        }
    }

    #[test]
    fn only_exact_prompt_adds() {
        assert!(asks_to_add(" Brainrot add\n"));
        assert!(!asks_to_add("brainrot add soap"));
        assert!(!asks_to_add("объясни brainrot add"));
    }

    #[test]
    fn only_exact_prompt_toggles() {
        assert_eq!(toggle(" Brainrot OFF\n"), Some(false));
        assert_eq!(toggle("brainrot on"), Some(true));
        assert_eq!(toggle("turn brainrot off please"), None);
    }
}
