#!/bin/sh
# Устанавливает bubbles и добавляет его в лаунчер приложений.
set -eu
cd "$(dirname "$0")"

cargo install --path . --force

bin="${CARGO_HOME:-$HOME/.cargo}/bin/bubbles"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$data/applications" "$data/icons/hicolor/scalable/apps"
cp bubbles.svg "$data/icons/hicolor/scalable/apps/bubbles.svg"

cat > "$data/applications/bubbles.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Bubbles
GenericName=Музыкальный плеер
Comment=TUI-плеер для локальной музыки
Exec="$bin"
Icon=$data/icons/hicolor/scalable/apps/bubbles.svg
Terminal=true
Categories=AudioVideo;Audio;Player;
Keywords=music;player;музыка;плеер;
DESKTOP

echo "Готово: bubbles установлен и добавлен в лаунчер."
