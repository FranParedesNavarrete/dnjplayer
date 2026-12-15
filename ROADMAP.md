# dnjplayer: Roadmap

Leyenda: `[ ]` pendiente · `[~]` en curso · `[x]` hecho · `[-]` descartado

## Ahora

- En curso: fluidez del visor remoto. Según Fran (15/12), un vídeo de 24 fps se ve a ~12 fps en dnjplayer.casa,
  con el audio perfecto. Falta saber si se pierden fotogramas en la app (mpv con salida `x11` en CPU) o en el VNC.
- Bloquea la release de Linux: Fran tiene que probarlo y verlo estable.
- Próximo: medir en `:99` y en el cliente, corregir el cuello de botella y pedir a Fran que lo pruebe otra vez.

## Fase L — Versión para Linux (rama `feat/linux`)

- [x] mpv incrustado bajo el webview en X11, con los controles por encima
- [x] Caída a la salida `x11` de mpv sin OpenGL por hardware
- [x] Paquetes deb, rpm y AppImage; README de Linux
- [x] MEGAcmd: ofrecer el paquete oficial de la distribución
- [x] Visor remoto en casa: Xvfb, x11vnc, noVNC y audio por WebSocket, en dnjplayer.casa
- [x] Audio del visor probado por Fran en un navegador real (15/12)
- [~] Visor a la velocidad real del vídeo (24/30 fps)
- [ ] Probar pantalla completa, HiDPI y un escritorio Linux con GPU real
- [ ] Fran da el visto bueno → push de `feat/linux`, PR y release
