# Brainrot

Даёшь задачу Claude Code или Codex — в окне по бокам от чата включаются видосы: Subway Surfers, резка мыла, мойка ковров. Агент закончил — видосы пропали.

Это не скилл: модель ничего не читает и не тратит токены. Хуки агента запускают маленькую программу на Rust (около 400 КБ). Фоновой службы нет, процесс живёт, только пока агент работает.

## Платформы

| | Чем показывает | Где стоят ролики |
| --- | --- | --- |
| Windows 10/11 | встроенный Media Foundation, ставить ничего не надо | в окне агента, двигаются и сворачиваются вместе с ним |
| Linux (x86_64, arm64) | [mpv](https://mpv.io): `sudo apt install mpv` | по краям экрана |

В Wayland нужен XWayland (обычно уже есть). Запомнить место после перетаскивания пока умеет только Windows-версия.

## Установка

Claude Code:

```powershell
claude plugin marketplace add pifagor4ikh/CLAUDE-BRAINROT
```

```powershell
claude plugin install brainrot@claude-brainrot
```

Чтобы видосы были только в одном проекте, запусти вторую команду в его папке с `--scope local`.

Codex:

```powershell
codex plugin marketplace add pifagor4ikh/CLAUDE-BRAINROT
```

```powershell
codex plugin add brainrot@claude-brainrot
```

Codex запускает хуки только после ручного подтверждения: перезапусти его и одобри хуки Brainrot (в CLI — `/hooks`). Вместо имени репозитория можно указать путь к локальной папке.

## Управление

| Действие | Что будет |
| --- | --- |
| клик | следующий ролик |
| перетащить | подвинуть, место запомнится |
| колесо | размер |
| средняя кнопка | звук (у первого ролика) |
| правая кнопка | убрать до следующей задачи |
| написать агенту `brainrot off` / `brainrot on` | выключить / включить, без траты токенов |

Когда агент ждёт разрешения или ответа, ролики прячутся: пора посмотреть в чат. Они вернутся, когда разрешённая команда закончится. После каждого закончившегося ролика может выскочить гость: Чубака или котокролик, у каждого шанс 5%. Он летает от края к краю, как логотип DVD, и рассыпается в пыль, как от щелчка Таноса. На Linux гость стоит посередине: mpv не умеет двигать своё окно. Позвать сразу: `brainrot demo chewbacca`, `brainrot demo catbunny`. Добавить своего: `python scripts/guest.py картинка.png имя` (нужны numpy, Pillow и ffmpeg).

## Свои видосы

В самом плагине видео нет, их ставит одна команда. Напиши в чат Claude Code или Codex:

```text
brainrot add
```

Она скачает с YouTube подборку на 133 ролика (около 330 МБ): Subway Surfers, мыло, ковры, пресс, Dota, Minecraft, мемы, сериалы, нейрослоп. Токены не тратятся, качается в фоне. Та же команда ещё раз покажет прогресс, а если загрузка прервалась — докачает остальное. Ролики, удалённые с YouTube, пропускаются.

Нужен свежий [yt-dlp](https://github.com/yt-dlp/yt-dlp) и ffmpeg. На Windows это одна установка, после неё перезапусти приложение:

```powershell
winget install yt-dlp.yt-dlp
```

В терминале можно добавить и своё, ролики лежат в `.brainrot/clips` в домашней папке:

```powershell
brainrot add "slime asmr"                 # тема (YouTube Shorts)
brainrot add https://www.tiktok.com/...   # ссылка на ролик или профиль
brainrot add C:\video.mp4                 # файл
```

Казино, ставки, скримеры и хорроры пропускаются, когда ищешь по теме. Скачанное остаётся на твоём компьютере, права на ролики — у их авторов.

Программа `brainrot` лежит в папке плагина `bin`. Остальные команды: `brainrot demo`, `brainrot config count=2`, `brainrot config reset`. Для любого другого агента: `brainrot start <id>` и `brainrot stop <id>`.

## Сборка

```powershell
cargo test
cargo build --release
Copy-Item target\release\brainrot.exe plugin\bin\
```

Бинарники для Linux собираются с любой системы: `pip install cargo-zigbuild ziglang`, затем `python scripts/build_unix.py`. Живая проверка: `sh scripts/smoke.sh`.

Код — MIT.
