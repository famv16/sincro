#!/usr/bin/env bash
# Package Sincro for Linux (x86_64): builds the release binary and creates a
# portable tarball in dist/. With --install it also installs for the user
# (~/.local/bin, .desktop entry, icons, app data dir).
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
cp target/release/$NAME "$DIST/$NAME"
cp assets/icon.svg "$DIST/${NAME}.svg"
cp assets/fonts/Inter-LICENSE.txt assets/fonts/JetBrainsMono-OFL.txt "$DIST/" 2>/dev/null || true

cat > "$DIST/${NAME}.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Sincro
Comment=Alineador de subtítulos SRT con Whisper
Exec=$NAME %f
Icon=${NAME}
Terminal=false
Categories=AudioVideo;Audio;Video;Utility;
MimeType=application/x-subrip;
StartupWMClass=Sincro
EOF

cat > "$DIST/README.txt" <<EOF
Sincro $VERSION (Linux x86_64)
============================
Aplicación de escritorio para alinear subtítulos SRT contra audio usando Whisper.

Instalación para el usuario:
  ./install.sh

Uso:
  sincro                 abre la interfaz
  sincro archivo.srt     abre la interfaz con un SRT
  sincro archivo.srt audio.mp3
  sincro align audio.srt salida.srt   modo consola (sin interfaz)

Modelos de Whisper:
  Se descargan automáticamente en ~/.local/share/sincro/models al primer uso
  (por defecto "base"; override con SINCRO_MODEL=small).
Datos/config:
  ~/.local/share/sincro/ (settings.json, recent.json, models/)
EOF

cat > "$DIST/install.sh" <<EOF
#!/usr/bin/env bash
# Instala Sincro para el usuario actual (no requiere root).
set -euo pipefail
HERE="\$(cd "\$(dirname "\${BASH_SOURCE[0]}")" && pwd)"
mkdir -p "\$HOME/.local/bin" "\$HOME/.local/share/applications" "\$HOME/.local/share/icons/hicolor/scalable/apps"
install -m 755 "\$HERE/$NAME" "\$HOME/.local/bin/$NAME"
install -m 644 "\$HERE/${NAME}.svg" "\$HOME/.local/share/icons/hicolor/scalable/apps/${NAME}.svg"
sed "s|Exec=$NAME|Exec=\$HOME/.local/bin/$NAME|" "\$HERE/${NAME}.desktop" > "\$HOME/.local/share/applications/${NAME}.desktop"
update-desktop-database "\$HOME/.local/share/applications" 2>/dev/null || true
echo "Sincro instalado en \$HOME/.local/bin/$NAME"
EOF
chmod +x "$DIST/install.sh" "$DIST/$NAME"

tar -C "$ROOT/dist" -czf "$ROOT/dist/${NAME}-linux-x86_64.tar.gz" "${NAME}-linux-x86_64"
echo "==> Portable: $ROOT/dist/${NAME}-linux-x86_64.tar.gz"

if [[ "${1:-}" == "--install" ]]; then
  bash "$DIST/install.sh"
fi
