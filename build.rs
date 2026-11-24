use std::{env, io::ErrorKind, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    println!("cargo:rerun-if-changed=assets/app-icon.rc");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let gnu = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    let resource = output.join(if gnu {
        "diary-icon.o"
    } else {
        "diary-icon.res"
    });
    let result = if gnu {
        Command::new("windres")
            .args(["-i", "assets/app-icon.rc", "-O", "coff", "-o"])
            .arg(&resource)
            .status()
    } else {
        Command::new("rc.exe")
            .arg("/nologo")
            .arg(format!("/fo{}", resource.display()))
            .arg("assets/app-icon.rc")
            .status()
    };
    match result {
        Ok(status) if status.success() => println!(
            "cargo:rustc-link-arg-bin=virtual-diary={}",
            resource.display()
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            println!("cargo:warning=Native resource compiler unavailable; the installer and window still carry the bundled icon.");
        }
        result => panic!("Windows application icon could not be compiled: {result:?}"),
    }
}
