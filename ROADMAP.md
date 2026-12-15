# dnjplayer: Roadmap

Leyenda: `[ ]` pendiente · `[~]` en curso · `[x]` hecho · `[-]` descartado

## Ahora

- Hecho (15/12): el visor va a 24 fps. El cuello de botella era x11vnc, no la app: `:99` muestra 24/24 fotogramas,
  pero noVNC pedía cada actualización tras recibir la anterior y con 40 ms de RTT llegaban 6-10 fps. Ahora sirve
  TigerVNC `x0vncserver` con ContinuousUpdates (`dnj-vnc`): 23-24 fps en el cliente con 40 ms de RTT.
- Bloquea la release de Linux: Fran tiene que probarlo y verlo estable.
- Próximo: que Fran pruebe dnjplayer.casa otra vez; luego el desgarro en `:99` (≈15 % de capturas con dos fotogramas).

## Fase L — Versión para Linux (rama `feat/linux`)

- [x] mpv incrustado bajo el webview en X11, con los controles por encima
- [x] Caída a la salida `x11` de mpv sin OpenGL por hardware
- [x] Paquetes deb, rpm y AppImage; README de Linux
- [x] MEGAcmd: ofrecer el paquete oficial de la distribución
- [x] Visor remoto en casa: Xvfb, TigerVNC (antes x11vnc), noVNC y audio por WebSocket, en dnjplayer.casa
- [x] Audio del visor probado por Fran en un navegador real (15/12)
- [x] Visor a la velocidad real del vídeo (24/30 fps): TigerVNC con ContinuousUpdates en lugar de x11vnc
- [ ] Desgarro en `:99`: ≈15 % de las capturas mezclan dos fotogramas (pintado de la superficie, `linux_surface.rs`)
- [ ] Probar pantalla completa, HiDPI y un escritorio Linux con GPU real
- [ ] Fran da el visto bueno → push de `feat/linux`, PR y release
