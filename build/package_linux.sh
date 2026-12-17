#!/usr/bin/env bash
# Empaqueta Sincro para Linux (x86_64): compila el binario release y arma un
# tarball portable en dist/ con iconos, lanzador .desktop e instalador de usuario.
# Uso:
#   ./build/package_linux.sh              -> solo empaqueta
#   ./build/package_linux.sh --install    -> empaqueta e instala en tu usuario
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NAME="sincro"
VERSION="$(grep '^version' "$ROOT/Cargo.toml" | head -1 | cut -d'"' -f2)"
DIST="$ROOT/dist/${NAME}-linux-x86_64"

cd "$ROOT"
echo "==> cargo build --release"
cargo build --release

rm -rf "$DIST"
mkdir -p "$DIST"
cp "target/release/$NAME" "$DIST/$NAME"
cp assets/icon.svg "$DIST/${NAME}.svg"
for s in 16 32 48 64 128 256; do
  if [ -f "assets/icons/${s}.png" ]; then
    cp "assets/icons/${s}.png" "$DIST/${s}.png"
  fi
done
cp assets/fonts/Inter-LICENSE.txt assets/fonts/JetBrainsMono-OFL.txt "$DIST/" 2>/dev/null || true

cat > "$DIST/${NAME}.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Version=1.0
Name=Sincro
Comment=Alineador de subtitulos SRT con Whisper
Exec=$NAME %f
Icon=$NAME
Terminal=false
Categories=AudioVideo;Audio;Video;Utility;
Keywords=subtitulos;srt;whisper;alinear;
MimeType=application/x-subrip;
StartupWMClass=Sincro
DESKTOP

cat > "$DIST/README.txt" <<README
Sincro $VERSION (Linux x86_64)
==============================
Aplicacion de escritorio para alinear subtitulos SRT contra audio usando Whisper.

Instalar para tu usuario (sin root, queda con icono y entrada en el menu):
  ./install.sh
o desde la carpeta build del repo:
  ./build/package_linux.sh --install

Uso:
  sincro                  abre la interfaz
  sincro archivo.srt      abre la interfaz con un SRT
  sincro archivo.srt audio.mp3
  sincro align audio.srt salida.srt   modo consola (sin interfaz)

Modelos de Whisper (livianos: se bajan solos):
  La app NO incluye modelos. La primera vez que transcribis o alineas con un
  modelo, lo descarga a ~/.local/share/sincro/models con aviso y progreso en
  notificaciones (se puede cancelar). Solo baja el modelo que elijas.

Datos/config:
  ~/.local/share/sincro/ (settings.json, proyectos, models/, demucs/)

Desinstalar:
  ~/.local/bin/sincro-uninstall   (quita programa, iconos y lanzador; conserva datos)
README

cat > "$DIST/install.sh" <<'INSTALL'
#!/usr/bin/env bash
# Instala Sincro para el usuario actual (no requiere root):
# binario, iconos en hicolor, lanzador .desktop y desinstalador.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="$HOME/.local/bin/sincro"
APPS="$HOME/.local/share/applications"
ICONS="$HOME/.local/share/icons/hicolor"

mkdir -p "$HOME/.local/bin" "$APPS" "$ICONS/scalable/apps"
install -m 755 "$HERE/sincro" "$BIN"

if [ -f "$HERE/sincro.svg" ]; then
  install -m 644 "$HERE/sincro.svg" "$ICONS/scalable/apps/sincro.svg"
fi
for s in 16 32 48 64 128 256; do
  if [ -f "$HERE/${s}.png" ]; then
    mkdir -p "$ICONS/${s}x${s}/apps"
    install -m 644 "$HERE/${s}.png" "$ICONS/${s}x${s}/apps/sincro.png"
  fi
done

cat > "$APPS/sincro.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Version=1.0
Name=Sincro
Comment=Alineador de subtitulos SRT con Whisper
Exec=$BIN %f
Icon=sincro
Terminal=false
Categories=AudioVideo;Audio;Video;Utility;
Keywords=subtitulos;srt;whisper;alinear;
MimeType=application/x-subrip;
StartupWMClass=Sincro
DESKTOP

cat > "$HOME/.local/bin/sincro-uninstall" <<'UNINSTALL'
#!/usr/bin/env bash
# Desinstala Sincro del usuario (conserva ~/.local/share/sincro con proyectos y modelos).
set -euo pipefail
rm -f "$HOME/.local/bin/sincro" "$HOME/.local/bin/sincro-uninstall"
rm -f "$HOME/.local/share/applications/sincro.desktop"
rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/sincro.svg"
for s in 16 32 48 64 128 256; do
  rm -f "$HOME/.local/share/icons/hicolor/${s}x${s}/apps/sincro.png"
done
command -v update-desktop-database >/dev/null && update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Sincro desinstalado. Tus proyectos y modelos quedan en ~/.local/share/sincro"
UNINSTALL
chmod +x "$HOME/.local/bin/sincro-uninstall"

command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$ICONS" 2>/dev/null || true

echo "Sincro instalado en $BIN"
echo "Lanzador: $APPS/sincro.desktop (con icono en el menu de aplicaciones)"
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) echo "Nota: ~/.local/bin no esta en tu PATH; podes abrirlo desde el menu o ejecutar $BIN" ;;
esac
INSTALL
chmod +x "$DIST/install.sh" "$DIST/$NAME"

tar -C "$ROOT/dist" -czf "$ROOT/dist/${NAME}-linux-x86_64.tar.gz" "${NAME}-linux-x86_64"
( cd "$ROOT/dist" && sha256sum "${NAME}-linux-x86_64.tar.gz" > SHA256SUMS.txt ) || true
echo "==> Portable: $ROOT/dist/${NAME}-linux-x86_64.tar.gz"

case "${1:-}" in
  --install)
    bash "$DIST/install.sh"
    ;;
  --uninstall)
    if [ -x "$HOME/.local/bin/sincro-uninstall" ]; then
      "$HOME/.local/bin/sincro-uninstall"
    else
      echo "Sincro no esta instalado para este usuario"
    fi
    ;;
esac
