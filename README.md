# bubbles — быстрый TUI-плеер

Без баз данных, демонов и Rust-зависимостей. Нужны Rust и ffmpeg (ffplay, ffprobe, ffmpeg).
Работает в Linux и macOS.

## Установка

    # ffmpeg: выберите свою систему
    sudo apt install ffmpeg        # Debian, Ubuntu, Mint
    sudo pacman -S ffmpeg          # Arch
    sudo dnf install ffmpeg        # Fedora (полная версия есть в RPM Fusion)
    brew install ffmpeg            # macOS

    cd Bubbles
    sh install.sh        # ставит bubbles и добавляет его в лаунчер
    bubbles

Если команда `bubbles` не находится, добавьте `~/.cargo/bin` в PATH.

## Папка с музыкой

По умолчанию `~/Music`, подпапки сканируются все. Изменить можно так:

    bubbles /mnt/disk/music
    MUSIC_DIR=~/Downloads bubbles

или в `src/config.rs` (`DEFAULT_MUSIC_DIR`), после чего повторить `sh install.sh`.

## Клавиши

Подсказки открываются отдельным окном по `h`, закрываются по `h` или `Esc`.

| Клавиша | Действие |
|---|---|
| ↑ ↓ / j k, PgUp PgDn, g G | движение по списку |
| Enter | играть |
| Пробел | пауза |
| ← → | перемотка на 5 секунд |
| n / p | следующий / предыдущий |
| / или Tab | поиск (по названию, артисту, альбому, пути) |
| Esc | сбросить поиск |
| s | вперемешку |
| r | повтор: все, один, выкл |
| + - | громкость |
| c | перейти к играющему треку |
| h или ? | окно подсказок |
| q, Ctrl+C | выход |

Горячие клавиши работают и в русской раскладке. Мышь: клик по прогресс-бару перематывает,
повторный клик по выбранному треку запускает его, колесо листает список.

## Обложки

Берётся картинка из тегов файла, иначе `cover` / `folder` / `front` / `album` (jpg, png, webp)
из той же папки. Если ничего нет, рисуется цветная пластинка.
Настоящими пикселями обложка рисуется в терминалах с протоколом kitty (kitty, Ghostty, WezTerm,
Konsole) или sixel (foot и другие). В остальных, например в Alacritty, используются цветные блоки.
Режим можно задать вручную: `BUBBLES_ART=kitty|sixel|blocks bubbles`.

## Панель и медиаклавиши

Плеер поддерживает MPRIS (D-Bus): виджет `media` в панели Noctalia, `playerctl` и медиаклавиши
показывают трек с обложкой и управляют воспроизведением.

## Лаунчер (Noctalia v5)

`install.sh` создаёт `~/.local/share/applications/bubbles.desktop` с `Terminal=true`.
Терминал Noctalia берёт из переменной `TERMINAL`, а без неё ищет сам.

## Кэш

Теги запоминаются в `~/.cache/bubbles/tags-v2.tsv`, чтобы следующий запуск был быстрее. Файл можно удалить.
