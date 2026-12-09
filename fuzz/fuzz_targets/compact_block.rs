#![no_main]
//! Bloque compacto hostil: decodificar, re-codificar a los mismos bytes, armarlo con una
//! mempool vacía y completarlo con lo que sobre de la entrada. Nunca hay pánico.
use libfuzzer_sys::fuzz_target;
use quantic_mempool::Mempool;
use quantic_node::compact::{Partial, Reconstruct};
use quantic_p2p::compact::CompactBlock;
use quantic_primitives::{Decodable, encode::Reader};

fuzz_target!(|data: &[u8]| {
    let mut r = Reader::new(data);
    let Ok(cb) = CompactBlock::decode(&mut r) else {
        return;
    };
    let used = data.len() - r.remaining();
    let mut again = Vec::new();
    cb.encode(&mut again);
    assert_eq!(&again[..], &data[..used]);
    let rest: Vec<_> = {
        let mut r = Reader::new(&data[used..]);
        let mut v = Vec::new();
        while let Ok(t) = quantic_primitives::Transaction::decode(&mut r) {
            v.push(t);
            if v.len() > 64 {
                break;
            }
        }
        v
    };
    if let Reconstruct::Missing(p, idx) = Partial::start(cb, &Mempool::default(), &[]) {
        let n = idx.len().min(rest.len());
        let _ = p.fill(rest[..n].to_vec());
    }
});
