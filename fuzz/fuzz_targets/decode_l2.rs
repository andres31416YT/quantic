#![no_main]
//! Decodificadores de la L2 (`quantic_l2_federada::codigo`): lo que el servicio lee de disco y de
//! la API. Nunca entran en pánico ni reservan más de lo que traen los datos, y lo que decodifican
//! se vuelve a codificar en los mismos bytes (codificación canónica).
use libfuzzer_sys::fuzz_target;
use quantic_l2_federada::codigo;

fuzz_target!(|data: &[u8]| {
    if let Ok(p) = codigo::publicacion_de_bytes(data) {
        assert_eq!(codigo::publicacion_a_bytes(&p), data);
    }
    if let Ok(f) = codigo::firmada_de_bytes(data) {
        assert_eq!(codigo::firmada_a_bytes(&f), data);
    }
});
