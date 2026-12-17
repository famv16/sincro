Sincro (Windows x64)
====================
Aplicacion de escritorio para alinear subtitulos SRT contra audio/video usando Whisper.

Que incluye este instalador
  - Sincro (interfaz nativa, sin navegador ni Python)
  - Iconos y accesos directos en el menu Inicio y el escritorio

Modelos (livianos: se bajan solos)
  Sincro NO incluye los modelos de Whisper para que la instalacion sea liviana.
  Al transcribir o alinear la primera vez con un modelo, la app lo descarga
  automaticamente a:
      %LOCALAPPDATA%\..\Local\sincro\models   (o %USERPROFILE%\.local\share\sincro\models)
  y avisa el progreso en las notificaciones (se puede cancelar). Podes elegir
  tiny/base/small/medium en Configuracion > Whisper; solo se baja el que uses.

Opcional (nube y Demucs)
  - Groq / Gemini: gratis con tu propia API key (Configuracion > Whisper/Gemini).
  - Separar voz (Demucs): un boton en Configuracion > Whisper; Sincro baja un
    Python portatil y los paquetes en su propia carpeta, sin tocar el sistema.

Datos del usuario
  %APPDATA%..\Local\sincro\  (o ~/.local/share/sincro): settings.json, proyectos, modelos.

Desinstalar
  Panel de control > Aplicaciones > Sincro > Desinstalar
  (o el acceso directo uninstall.exe en la carpeta de instalacion).
  Los proyectos y modelos en la carpeta de datos se conservan.

Atajos
  Espacio: play/pausa   Flechas izq/der: +-2 s
  Arriba/Abajo: cue anterior/siguiente   L: loop   S: partir   N: nuevo
  Supr: borrar   Ctrl+Z/Y: deshacer/rehacer   Ctrl+C/V: copiar/pegar
  F11: pantalla completa
