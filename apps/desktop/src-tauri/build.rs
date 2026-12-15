fn main() {
    // Linux: tauri-plugin-libmpv busca libmpv-wrapper.so junto al ejecutable y en
    // `<exe>/lib`, y si no lo encuentra hace dlopen del nombre pelado. Ninguna de
    // las dos rutas existe en Linux: el .deb y el AppImage dejan el binario en
    // `usr/bin` y los recursos en `usr/lib/dnjplayer/`, y en desarrollo el binario
    // está en `target/<perfil>/`. Para un dlopen por nombre, glibc consulta el
    // RUNPATH del objeto que llama, que es nuestro ejecutable (el plugin se enlaza
    // estáticamente en él), así que basta con apuntarlo a las dos ubicaciones.
    // En el AppImage linuxdeploy sustituye este RUNPATH por `$ORIGIN/../lib`; por
    // eso tauri.linux.conf.json copia además el wrapper a `usr/lib/` del AppImage.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/dnjplayer/lib:$ORIGIN/../../lib");
    }
    tauri_build::build();
}
