//! Paquete oficial de MEGAcmd para la distribución Linux en la que corre la app.
//!
//! MEGA publica sus paquetes en `https://mega.nz/linux/repo/<repo>/<arch>/` y, junto
//! a los ficheros versionados, deja un alias estable por repositorio
//! (`megacmd-xUbuntu_24.04_amd64.deb`, `megacmd-Fedora_44.x86_64.rpm`…). Solo se
//! construyen URLs con esa forma, comprobada el 2026-12-15; si la versión de la
//! distro ya no está en el repo, la UI ofrece además la página oficial.

use serde::Serialize;

const REPO: &str = "https://mega.nz/linux/repo";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MegaCmdPackage {
    /// Nombre legible de la distro (`PRETTY_NAME`).
    pub distro: String,
    pub url: String,
    pub file_name: String,
    /// Comando para instalarlo desde una terminal.
    pub install_command: String,
}

/// Valor de una clave de `/etc/os-release`, sin comillas.
fn field<'a>(os_release: &'a str, key: &str) -> Option<&'a str> {
    os_release.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').trim_matches('\''))
    })
}

/// Versión de Ubuntu de la que deriva una distro (Linux Mint, Pop!_OS…), que no
/// publican en `VERSION_ID` sino en `UBUNTU_CODENAME`.
fn ubuntu_version(codename: &str) -> Option<&'static str> {
    match codename {
        "jammy" => Some("22.04"),
        "noble" => Some("24.04"),
        "resolute" => Some("26.04"),
        _ => None,
    }
}

fn major(version: &str) -> &str {
    version.split('.').next().unwrap_or(version)
}

/// Paquete para el contenido de `/etc/os-release` y la arquitectura de Rust
/// (`std::env::consts::ARCH`). `None` si MEGA no publica paquete para ella: la UI
/// enlaza entonces a la página oficial.
pub fn package_for(os_release: &str, arch: &str) -> Option<MegaCmdPackage> {
    if arch != "x86_64" {
        return None;
    }
    let id = field(os_release, "ID")?;
    let like = field(os_release, "ID_LIKE").unwrap_or("");
    let version = field(os_release, "VERSION_ID").unwrap_or("");
    let distro = field(os_release, "PRETTY_NAME").unwrap_or(id).to_string();
    let is = |name: &str| id == name || like.split_whitespace().any(|l| l == name);

    let deb = |repo: String| {
        let file_name = format!("megacmd-{repo}_amd64.deb");
        let url = format!("{REPO}/{repo}/amd64/{file_name}");
        let install_command = format!("wget {url} && sudo apt install \"./{file_name}\"");
        (url, file_name, install_command)
    };
    let rpm = |repo: String, installer: &str| {
        let file_name = format!("megacmd-{repo}.x86_64.rpm");
        let url = format!("{REPO}/{repo}/x86_64/{file_name}");
        let install_command = format!("sudo {installer} install {url}");
        (url, file_name, install_command)
    };

    let (url, file_name, install_command) = if id == "ubuntu" {
        deb(format!("xUbuntu_{version}"))
    } else if id == "debian" {
        deb(format!("Debian_{}", major(version)))
    } else if is("ubuntu") {
        // Derivada de Ubuntu: la versión base sale del nombre en clave.
        let base = ubuntu_version(field(os_release, "UBUNTU_CODENAME")?)?;
        deb(format!("xUbuntu_{base}"))
    } else if id == "fedora" {
        rpm(format!("Fedora_{version}"), "dnf")
    } else if id == "almalinux" {
        rpm(format!("AlmaLinux_{}", major(version)), "dnf")
    } else if id == "centos" {
        rpm(format!("CentOS_Stream_{}", major(version)), "dnf")
    } else if id == "opensuse-tumbleweed" {
        rpm("openSUSE_Tumbleweed".to_string(), "zypper")
    } else if id == "opensuse-leap" {
        rpm(format!("openSUSE_Leap_{version}"), "zypper")
    } else if is("arch") {
        let file_name = "megacmd-x86_64.pkg.tar.zst".to_string();
        let url = format!("{REPO}/Arch_Extra/x86_64/{file_name}");
        let install_command = format!("wget {url} && sudo pacman -U \"./{file_name}\"");
        (url, file_name, install_command)
    } else {
        return None;
    };

    Some(MegaCmdPackage { distro, url, file_name, install_command })
}

/// Paquete para el sistema actual (`None` fuera de Linux o en distros sin paquete).
pub fn current_package() -> Option<MegaCmdPackage> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let os_release = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok()?;
    package_for(&os_release, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBUNTU: &str = "PRETTY_NAME=\"Ubuntu 24.04.5 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nID=ubuntu\nID_LIKE=debian\nUBUNTU_CODENAME=noble\n";

    #[test]
    fn ubuntu_gets_its_own_repo() {
        let p = package_for(UBUNTU, "x86_64").unwrap();
        assert_eq!(p.distro, "Ubuntu 24.04.5 LTS");
        assert_eq!(p.url, "https://mega.nz/linux/repo/xUbuntu_24.04/amd64/megacmd-xUbuntu_24.04_amd64.deb");
        assert_eq!(
            p.install_command,
            "wget https://mega.nz/linux/repo/xUbuntu_24.04/amd64/megacmd-xUbuntu_24.04_amd64.deb && sudo apt install \"./megacmd-xUbuntu_24.04_amd64.deb\""
        );
    }

    #[test]
    fn mint_maps_to_its_ubuntu_base() {
        let mint = "PRETTY_NAME=\"Linux Mint 22\"\nID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"22\"\nUBUNTU_CODENAME=noble\n";
        let p = package_for(mint, "x86_64").unwrap();
        assert_eq!(p.file_name, "megacmd-xUbuntu_24.04_amd64.deb");
    }

    #[test]
    fn debian_uses_the_major_version() {
        let debian = "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nID=debian\nVERSION_ID=\"12\"\n";
        assert_eq!(package_for(debian, "x86_64").unwrap().file_name, "megacmd-Debian_12_amd64.deb");
    }

    #[test]
    fn fedora_installs_straight_from_the_url() {
        let fedora = "NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=44\nPRETTY_NAME=\"Fedora Linux 44\"\n";
        let p = package_for(fedora, "x86_64").unwrap();
        assert_eq!(p.url, "https://mega.nz/linux/repo/Fedora_44/x86_64/megacmd-Fedora_44.x86_64.rpm");
        assert_eq!(p.install_command, format!("sudo dnf install {}", p.url));
    }

    #[test]
    fn arch_and_derivatives_use_arch_extra() {
        let manjaro = "NAME=\"Manjaro Linux\"\nID=manjaro\nID_LIKE=arch\n";
        assert_eq!(package_for(manjaro, "x86_64").unwrap().file_name, "megacmd-x86_64.pkg.tar.zst");
    }

    #[test]
    fn unknown_distro_or_arch_falls_back_to_the_page() {
        assert!(package_for("ID=gentoo\n", "x86_64").is_none());
        assert!(package_for(UBUNTU, "aarch64").is_none());
        let unknown_mint = "ID=linuxmint\nID_LIKE=ubuntu\nUBUNTU_CODENAME=focal\n";
        assert!(package_for(unknown_mint, "x86_64").is_none());
    }
}
