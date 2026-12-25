//! Видосы на экране, пока ИИ-агент работает.
//!
//! `brainrot hook` вызывается хуками агента и передаёт событие плееру. Плеер — отдельный
//! процесс, который живёт, только пока есть работающие сессии.

mod clips;
mod config;
mod hook;
mod message;
mod sessions;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

use message::Message;
use platform::{host, ipc, player};
use std::process::ExitCode;

const HELP: &str = "\
brainrot — видосы на экране, пока ИИ-агент работает

  brainrot demo                  показать плеер (закрыть: правый клик)
  brainrot demo <гость>          сразу позвать гостя: chewbacca, catbunny
  brainrot add                   скачать подборку: Subway Surfers, мыло, мемы, кино... Повтор докачает
  brainrot add <что угодно>...   ссылка (TikTok, YouTube...), файл или тема
  brainrot on | off              включить или выключить
  brainrot config [ключ=знач]    count=1..6, muted=true|false, reset
  brainrot start | stop <id>     ручное управление для любого другого агента
  brainrot hook                  обработчик хуков (JSON в stdin)

Мышь: клик — следующий ролик, перетаскивание — подвинуть, колесо — размер,
средняя кнопка — звук, правая — убрать до следующей задачи.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["hook"] => {
            hook::run();
            Ok(())
        }
        ["play", verb, session, transcript, host] => {
            player::run(&Message::new(verb, session, transcript).with_host(host.parse().unwrap_or(0)))
        }
        ["demo"] => player::run(&Message::new("start", sessions::DEMO, "").with_host(host::find())),
        ["demo", guest] => {
            player::run(&Message::new("start", &format!("{}-{guest}", sessions::DEMO), "").with_host(host::find()))
        }
        ["start", session] => {
            ipc::start(&Message::new("start", session, "").with_host(host::find()));
            Ok(())
        }
        ["stop", session] => {
            ipc::send(&Message::new("stop", session, ""));
            Ok(())
        }
        ["on"] => config::set_enabled(true),
        ["off"] => {
            ipc::send(&Message::new("quit", "", ""));
            config::set_enabled(false)
        }
        ["add", ref items @ ..] => clips::add(items),
        ["config", ref pairs @ ..] => config::command(pairs),
        _ => {
            println!("{HELP}");
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("brainrot: {error}");
            ExitCode::FAILURE
        }
    }
}
