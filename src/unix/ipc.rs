//! Связь хука с плеером через сокет `~/.brainrot/player.sock`.

use crate::{config::home, message::Message};
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::{net::UnixStream, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

pub fn socket() -> PathBuf {
    home().join("player.sock")
}

/// Отправляет команду работающему плееру; `false`, если плеера нет.
pub fn send(message: &Message) -> bool {
    let exchange = || -> std::io::Result<bool> {
        let mut stream = UnixStream::connect(socket())?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.write_all(&message.encode())?;
        stream.shutdown(Shutdown::Write)?;
        // Плеер отвечает байтом, только если принял команду, а не закрывался в этот момент.
        Ok(stream.read(&mut [0])? == 1)
    };
    exchange().unwrap_or(false)
}

/// Как `send`, но запускает плеер, если его нет.
pub fn start(message: &Message) {
    if send(message) {
        return;
    }
    launch(&["play", &message.verb, &message.session, &message.transcript, "0"]);
}

/// Запускает ещё один `brainrot`, который переживёт хук.
pub fn launch(args: &[&str]) {
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = Command::new(exe)
        .args(args)
        // Каналы хука не наследуем, иначе агент ждал бы их закрытия; группа своя, чтобы
        // Ctrl+C в терминале агента не убивал плеер.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}
