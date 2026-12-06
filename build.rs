//! Compila el icono de Windows del ejecutable sin dependencias externas.
//!
//! Busca `rc.exe` en `PATH`, en la variable `RC` o en el Windows SDK instalado
//! y enlaza el `.res` resultante. Si no hay SDK, el build sigue sin icono.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if !cfg!(windows) || std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let icon = manifest.join("assets").join("icon.ico");
    if !icon.is_file() {
        println!(
            "cargo:warning=no se encontró assets/icon.ico; el .exe usará el icono por defecto"
        );
        return;
    }

    let rc_path = out.join("rgb-lite-icon.rc");
    let res_path = out.join("rgb-lite-icon.res");
    // Ruta relativa a la raíz del crate (rc.exe se ejecuta con ese cwd) para
    // no tener que escapar las barras invertidas que rc interpreta como
    // secuencias de escape dentro de una cadena.
    let source = "1 ICON \"assets/icon.ico\"\n";
    if let Err(error) = std::fs::write(&rc_path, source) {
        println!("cargo:warning=no se pudo escribir el .rc del icono: {error}");
        return;
    }

    let Some(rc) = find_rc() else {
        println!("cargo:warning=no se encontró rc.exe; el .exe usará el icono por defecto");
        return;
    };

    let status = Command::new(&rc)
        .current_dir(&manifest)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status();

    match status {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        Ok(status) => {
            println!("cargo:warning=rc.exe terminó con {status}; se omite el icono del .exe");
        }
        Err(error) => {
            println!("cargo:warning=no se pudo ejecutar rc.exe: {error}");
        }
    }
}

fn find_rc() -> Option<PathBuf> {
    if let Ok(rc) = std::env::var("RC") {
        let candidate = PathBuf::from(rc);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut roots = Vec::new();
    if let Ok(sdk) = std::env::var("WindowsSdkDir") {
        roots.push(PathBuf::from(sdk).join("bin"));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    roots.push(PathBuf::from(r"C:\Program Files\Windows Kits\10\bin"));
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\11\bin"));
    roots.push(PathBuf::from(r"C:\Program Files\Windows Kits\11\bin"));

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        versions.sort();

        for version in versions.iter().rev() {
            for arch in ["x64", "x86", "arm64"] {
                let candidate = version.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}
