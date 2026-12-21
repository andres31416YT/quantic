//! Bloques génesis.
//!
//! Solo **regtest** tiene génesis: es una red local, sin valor, que cada uno levanta en su
//! máquina. Mainnet y testnet no tienen génesis todavía (SUPUESTO S4): se crean en la
//! ceremonia de génesis (`docs/ceremonia-genesis.md`), junto con los custodios de checkpoints, y
//! solo con autorización explícita del responsable del proyecto. Sin génesis, el nodo arranca
//! sin cadena.
//!
//! Cada génesis es un dato, [`GenesisSpec`]: hora, mensaje e id. El bloque se arma con
//! [`build_from`] y se comprueba contra el id fijado, así un cambio de las reglas que altere el
//! génesis se nota al compilar las pruebas y no en la red. El día de la ceremonia solo hay que
//! pegar la hora, el mensaje y el id calculado en [`genesis_spec`].
//!
//! La coinbase del génesis no entra al conjunto UTXO (como en Bitcoin): paga a un compromiso
//! sin preimagen conocida y nunca se conecta.
use quantic_crypto::{
    hash::{sha256d, tagged},
    ids,
};
use quantic_primitives::{
    Amount, Block, BlockHeader, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};

use crate::{
    emission::subsidy,
    params::{ChainParams, Network},
    pow::{meets_target, target_from_bits},
};

/// Hora del génesis de regtest (5-dic-2026 00:00 UTC). Fija para que todos los nodos regtest
/// tengan el mismo génesis. También es la hora mínima que acepta [`check_ceremony_input`].
pub const REGTEST_GENESIS_TIME: u64 = 1_796_428_800;

/// Largo máximo del mensaje del génesis, bytes.
pub const MAX_NOTE_LEN: usize = 80;

/// Datos de un génesis: lo único que cambia de una red a otra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenesisSpec {
    /// Hora del encabezado (segundos Unix, UTC).
    pub time: u64,
    /// Mensaje de la coinbase (ASCII imprimible, 1 a [`MAX_NOTE_LEN`] bytes).
    pub note: &'static [u8],
    /// Id del bloque, calculado con [`build_from`]. Se fija para detectar cualquier cambio.
    pub id: Hash48,
}

/// Génesis de regtest. Id calculado con el código de este archivo; regtest es local y no
/// necesita ceremonia.
const REGTEST: GenesisSpec = GenesisSpec {
    time: REGTEST_GENESIS_TIME,
    note: b"Quantic regtest",
    id: hash48_hex(
        "e3a8461056890673b971b151f0868fa8e4e5754712d98bddb3346de357c629be\
         85042ea975a19c2a3f5712b338ea772e",
    ),
};

/// Datos del génesis de la red, si ya está definido.
pub fn genesis_spec(n: Network) -> Option<GenesisSpec> {
    match n {
        Network::Regtest => Some(REGTEST),
        // PENDIENTE(usuario): ceremonia de génesis de testnet (hora, mensaje e id).
        Network::Testnet => None,
        // PENDIENTE(usuario): ceremonia de génesis de mainnet (hora, mensaje e id).
        Network::Mainnet => None,
    }
}

/// Génesis de la red, si ya está definido.
///
/// # Panics
///
/// Si el bloque armado desde [`genesis_spec`] no da el id fijado. No es un error de la red sino
/// de los datos compilados (un id mal copiado o un cambio de reglas que altera el génesis): el
/// nodo no debe arrancar con una cadena distinta de la publicada.
pub fn genesis(p: &ChainParams) -> Option<Block> {
    let spec = genesis_spec(p.network)?;
    let b = match build_from(p, spec.time, spec.note) {
        Ok(b) => b,
        Err(e) => panic!("génesis de {} inválido: {e}", p.network.name()),
    };
    let id = ids::block_id(&b.header);
    if id != spec.id {
        panic!(
            "el génesis de {} da el id {id}, pero el fijado es {}: revise genesis_spec o el \
             cambio de reglas que lo alteró",
            p.network.name(),
            spec.id
        );
    }
    Some(b)
}

/// Por qué no se pudo armar un génesis.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GenesisError {
    /// El mensaje está vacío, es demasiado largo o no es ASCII imprimible.
    #[error("el mensaje debe ser ASCII imprimible de 1 a {MAX_NOTE_LEN} bytes")]
    BadNote,
    /// La hora es anterior al génesis de regtest (5-dic-2026).
    #[error("la hora {0} es anterior a {REGTEST_GENESIS_TIME} (5-dic-2026 00:00 UTC)")]
    TooEarly(u64),
    /// Ningún nonce de 32 bits cumple el objetivo con esta hora: hay que usar otra (por ejemplo
    /// un segundo después). Con la dificultad mínima de mainnet pasa en ~37 % de las horas.
    #[error("ningún nonce cumple el objetivo con la hora {0}: pruebe con otra hora")]
    NonceExhausted(u64),
    /// `pow_limit_bits` no da un objetivo válido.
    #[error("pow_limit_bits inválido")]
    BadBits,
}

/// Comprueba los datos que se eligen en la ceremonia: mensaje ASCII imprimible (espacio a `~`)
/// de 1 a 80 bytes y hora no anterior a [`REGTEST_GENESIS_TIME`].
pub fn check_ceremony_input(time: u64, note: &[u8]) -> Result<(), GenesisError> {
    if note.is_empty()
        || note.len() > MAX_NOTE_LEN
        || !note.iter().all(|c| (0x20..0x7f).contains(c))
    {
        return Err(GenesisError::BadNote);
    }
    if time < REGTEST_GENESIS_TIME {
        return Err(GenesisError::TooEarly(time));
    }
    Ok(())
}

/// Arma y mina un génesis con la dificultad mínima de la red. Determinista: busca el primer
/// nonce, desde 0, que cumple el objetivo. Para la herramienta de la ceremonia
/// (`quantic-ckp genesis`) y para [`genesis`].
pub fn build_from(p: &ChainParams, time: u64, note: &[u8]) -> Result<Block, GenesisError> {
    check_ceremony_input(time, note)?;
    let mut b = assemble(p, time, note, 0);
    let target = target_from_bits(b.header.bits).ok_or(GenesisError::BadBits)?;
    loop {
        if meets_target(&sha256d(&b.header.to_bytes()), target) {
            return Ok(b);
        }
        b.header.nonce = b
            .header
            .nonce
            .checked_add(1)
            .ok_or(GenesisError::NonceExhausted(time))?;
    }
}

/// Arma el génesis con un nonce dado, sin minar. Sirve para comprobar un génesis ya calculado
/// sin repetir la búsqueda (que con la dificultad de mainnet tarda minutos).
pub fn assemble(p: &ChainParams, time: u64, note: &[u8], nonce: u32) -> Block {
    let coinbase = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint::NULL,
            sequence: u32::MAX,
            witness: Witness(vec![note.to_vec()]),
        }],
        outputs: vec![TxOut {
            value: Amount(subsidy(0)),
            commitment: tagged(quantic_crypto::hash::tags::GENESIS, &[note]),
            reveal: None,
        }],
        lock_time: 0,
        extensions: Vec::new(),
    };
    let mut b = Block {
        header: BlockHeader {
            version: 1,
            prev_block: Hash48::ZERO,
            merkle_root: Hash48::ZERO,
            witness_root: Hash48::ZERO,
            time,
            bits: p.pow_limit_bits,
            nonce,
        },
        aux_pow: None,
        txs: vec![coinbase],
    };
    b.header.merkle_root = ids::tx_merkle_root(&b);
    b.header.witness_root = ids::witness_merkle_root(&b);
    b
}

/// `Hash48` desde 96 caracteres hex, en tiempo de compilación (un hex malo no compila).
const fn hash48_hex(s: &str) -> Hash48 {
    const fn nibble(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => panic!("hex inválido (use minúsculas)"),
        }
    }
    let b = s.as_bytes();
    assert!(b.len() == 96, "un Hash48 son 96 caracteres hex");
    let mut out = [0u8; 48];
    let mut i = 0;
    while i < 48 {
        out[i] = (nibble(b[2 * i]) << 4) | nibble(b[2 * i + 1]);
        i += 1;
    }
    Hash48(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_regtest_tiene_genesis() {
        assert!(genesis(&ChainParams::mainnet()).is_none());
        assert!(genesis(&ChainParams::testnet()).is_none());
        assert!(genesis_spec(Network::Mainnet).is_none());
        assert!(genesis_spec(Network::Testnet).is_none());
        let p = ChainParams::regtest();
        let g = genesis(&p).unwrap();
        assert_eq!(g, genesis(&p).unwrap(), "determinista");
        assert_eq!(g.header.prev_block, Hash48::ZERO);
        let target = target_from_bits(g.header.bits).unwrap();
        assert!(meets_target(&sha256d(&g.header.to_bytes()), target));
        assert_eq!(ids::tx_merkle_root(&g), g.header.merkle_root);
        assert_eq!(ids::block_id(&g.header), REGTEST.id);
        assert_eq!(assemble(&p, REGTEST.time, REGTEST.note, g.header.nonce), g);
    }

    /// Un cambio que altera el génesis no arranca otra cadena: se detiene. Aquí, otra dificultad.
    #[test]
    #[should_panic(expected = "pero el fijado es e3a8461056890673")]
    fn un_genesis_con_otro_id_no_arranca() {
        let mut p = ChainParams::regtest();
        p.pow_limit_bits = 0x207f_fffe;
        // Se puede armar y minar; lo único que falla es el id.
        assert!(build_from(&p, REGTEST.time, REGTEST.note).is_ok());
        genesis(&p);
    }

    #[test]
    fn datos_de_la_ceremonia() {
        let ok = REGTEST_GENESIS_TIME;
        assert!(check_ceremony_input(ok, b"x").is_ok());
        assert!(check_ceremony_input(ok, &[b'a'; 80]).is_ok());
        assert_eq!(check_ceremony_input(ok, b""), Err(GenesisError::BadNote));
        assert_eq!(
            check_ceremony_input(ok, &[b'a'; 81]),
            Err(GenesisError::BadNote)
        );
        assert_eq!(
            check_ceremony_input(ok, b"tab\there"),
            Err(GenesisError::BadNote)
        );
        assert_eq!(
            check_ceremony_input(ok, "ñ".as_bytes()),
            Err(GenesisError::BadNote)
        );
        assert_eq!(
            check_ceremony_input(ok - 1, b"x"),
            Err(GenesisError::TooEarly(ok - 1))
        );
        assert!(build_from(&ChainParams::regtest(), ok, b"").is_err());
    }

    #[test]
    fn hex_en_compilacion() {
        let h = hash48_hex(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f\
             202122232425262728292a2b2c2d2e2f",
        );
        assert_eq!(h.0[0], 0);
        assert_eq!(h.0[47], 0x2f);
        assert_eq!(REGTEST.id.to_string().len(), 96);
    }
}
