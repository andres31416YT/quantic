//! Regenera spec/vectors/hashes.json (solo cuando una QIP cambie el formato).
use quantic_crypto::hash::{merkle_root, sha3_384, tagged};

fn main() {
    let l: Vec<_> = [b"a", b"b", b"c"].iter().map(|x| sha3_384(*x)).collect();
    println!(
        "{{\n  \"sha3_384_empty\": \"{}\",\n  \"tagged_txid_abc\": \"{}\",\n  \"merkle_abc\": \"{}\"\n}}",
        sha3_384(b""),
        tagged("Quantic/txid", &[b"abc"]),
        merkle_root(&l)
    );
}
