#![no_main]
//! Ver `quantic_l2_servicio::fuzz::propuesta`: nunca entra en pánico ni reserva más de lo que traen
//! los datos.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| quantic_l2_servicio::fuzz::propuesta(data));
