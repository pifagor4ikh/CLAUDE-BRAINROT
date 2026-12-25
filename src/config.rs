//! Настройки: `~/.brainrot/config.txt`, строки `ключ=значение`.
//!
//! Папка лежит в профиле, а не в AppData: для процессов из MSIX-приложений (Claude Desktop)
//! Windows подменяет AppData частной копией.

use std::{fs, io, path::PathBuf};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const MAX_COUNT: usize = 6;

/// Отступы ролика от правого (или левого) и нижнего края окна агента.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub right: bool,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub count: usize,
    pub muted: bool,
    /// Ширина ролика в пикселях; `None` — подобрать под окно.
    pub width: Option<i32>,
    /// Куда ролик передвинули мышью; остальные стоят на местах по умолчанию.
    pub places: [Option<Place>; MAX_COUNT],
}

impl Default for Config {
    fn default() -> Self {
        Self { count: 4, muted: true, width: None, places: [None; MAX_COUNT] }
    }
}

pub fn home() -> PathBuf {
    if let Some(path) = std::env::var_os("BRAINROT_HOME") {
        return path.into();
    }
    let profile = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    PathBuf::from(std::env::var_os(profile).unwrap_or_default()).join(".brainrot")
}

pub fn enabled() -> bool {
    !home().join("off").exists()
}

pub fn set_enabled(on: bool) -> Result<()> {
    let flag = home().join("off");
    if on {
        match fs::remove_file(flag) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    } else {
        fs::create_dir_all(home())?;
        fs::write(flag, "")?;
    }
    Ok(())
}

impl Config {
    pub fn load() -> Self {
        let mut config = Self::default();
        for line in fs::read_to_string(home().join("config.txt")).unwrap_or_default().lines() {
            // Битая строка не должна мешать работе: остаётся значение по умолчанию.
            let _ = config.set(line);
        }
        config
    }

    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(home())?;
        fs::write(home().join("config.txt"), self.to_text())?;
        Ok(())
    }

    fn to_text(&self) -> String {
        let mut text = format!("count={}\nmuted={}\n", self.count, self.muted);
        if let Some(width) = self.width {
            text += &format!("width={width}\n");
        }
        for (i, place) in self.places.iter().enumerate() {
            if let Some(Place { right, x, y }) = place {
                let side = if *right { "right" } else { "left" };
                text += &format!("place{i}={side},{x},{y}\n");
            }
        }
        text
    }

    fn set(&mut self, pair: &str) -> Result<()> {
        let bad = || format!("не понял настройку: {pair}");
        let (key, value) = pair.split_once('=').ok_or_else(bad)?;
        let value = value.trim();
        match (key.trim(), value) {
            ("count", _) => {
                self.count = value.parse().ok().filter(|n| (1..=MAX_COUNT).contains(n)).ok_or_else(bad)?;
            }
            ("muted", _) => self.muted = value.parse().map_err(|_| bad())?,
            ("width", _) => self.width = Some(value.parse().map_err(|_| bad())?),
            (key, _) => {
                let index = key.strip_prefix("place").and_then(|i| i.parse::<usize>().ok());
                let slot = index.and_then(|i| self.places.get_mut(i)).ok_or_else(bad)?;
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                let [side @ ("left" | "right"), x, y] = parts[..] else { return Err(bad().into()) };
                *slot = Some(Place { right: side == "right", x: x.parse()?, y: y.parse()? });
            }
        }
        Ok(())
    }
}

pub fn command(pairs: &[&str]) -> Result<()> {
    let mut config = Config::load();
    for pair in pairs {
        if *pair == "reset" {
            config = Config::default();
            continue;
        }
        config.set(pair)?;
        // Другое число роликов — прежние размер и места уже не подходят.
        if pair.starts_with("count") {
            (config.width, config.places) = (None, [None; MAX_COUNT]);
        }
    }
    if !pairs.is_empty() {
        config.save()?;
        println!("Сохранено, применится при следующем показе.");
    }
    print!("{}", config.to_text());
    println!("папка: {}", home().display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips() {
        let mut config = Config { count: 2, muted: false, width: Some(250), ..Default::default() };
        config.places[1] = Some(Place { right: true, x: 12, y: -4 });
        let mut parsed = Config::default();
        for line in config.to_text().lines() {
            parsed.set(line).unwrap();
        }
        assert_eq!(parsed, config);
    }

    #[test]
    fn rejects_bad_values() {
        for pair in ["count=0", "count=99", "muted=da", "place9=left,1,1", "place0=up,1,1", "place0=left,1", "nope=1", "count"] {
            assert!(Config::default().set(pair).is_err(), "{pair}");
        }
    }
}
