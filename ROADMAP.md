# dnjplayer: Roadmap

Leyenda: `[ ]` pendiente · `[~]` en curso · `[x]` hecho · `[-]` descartado

## Ahora

- Hecho (15/12): Fran ve el visor a 24 fps (TigerVNC con ContinuousUpdates en vez de x11vnc) y autoriza publicar.
  `feat/linux` subida con PR a `main` (sin mergear, lo decide Fran); deb, rpm y AppImage 1.6.1 en la release v1.6.1.
- Pendiente: auto-update en Linux. Necesita la clave de firma de Tauri, que no está en casa; sin ella no hay
  `.sig` ni entrada `linux-x86_64` en `latest.json`.
- Próximo: el desgarro en `:99` y probar en un escritorio Linux con GPU real.

## Fase L — Versión para Linux (rama `feat/linux`)

- [x] mpv incrustado bajo el webview en X11, con los controles por encima
- [x] Caída a la salida `x11` de mpv sin OpenGL por hardware
- [x] Paquetes deb, rpm y AppImage; README de Linux
- [x] MEGAcmd: ofrecer el paquete oficial de la distribución
- [x] Visor remoto en casa: Xvfb, TigerVNC (antes x11vnc), noVNC y audio por WebSocket, en dnjplayer.casa
- [x] Audio del visor probado por Fran en un navegador real (15/12)
- [x] Visor a la velocidad real del vídeo (24/30 fps): TigerVNC con ContinuousUpdates en lugar de x11vnc
- [x] Sesión de Mega dada por cerrada mientras MEGAcmd la restaura (rama `fix/linux-mega-session`, 22/12)
- [ ] Publicar ese arreglo: merge a `main`, release y actualizar la app de casa
- [ ] Desgarro en `:99`: ≈15 % de las capturas mezclan dos fotogramas (pintado de la superficie, `linux_surface.rs`)
- [ ] Probar pantalla completa, HiDPI y un escritorio Linux con GPU real
- [x] Fran da el visto bueno → push de `feat/linux`, PR y paquetes en la release v1.6.1 (15/12)
- [ ] Merge del PR a `main` (lo hace Fran)
- [ ] Auto-update en Linux: firmar los paquetes con la clave de Tauri (no está en casa) y añadir `linux-x86_64` a `latest.json`
