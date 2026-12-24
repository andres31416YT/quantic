#![no_main]
//! Ver `quantic_l2_servicio::fuzz::pendientes`. Escribe en una carpeta propia del proceso, dentro de
//! la carpeta temporal (`TMPDIR`).
use std::{path::PathBuf, sync::OnceLock};

use libfuzzer_sys::fuzz_target;

fn carpeta() -> &'static PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| std::env::temp_dir().join(format!("fuzz-l2_pendientes-{}", std::process::id())))
}

fuzz_target!(|data: &[u8]| quantic_l2_servicio::fuzz::pendientes(carpeta(), data));
