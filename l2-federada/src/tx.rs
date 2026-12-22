//! Transacciones de la L2 y su firma híbrida.
use quantic_crypto::{
    hash::{tagged, tags},
    hybrid,
};
use quantic_primitives::{Hash48, OutPoint};
use thiserror::Error;

use crate::etiquetas::{FIRMA, TXID};

/// Una transacción de la L2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tx {
    /// Pago entre cuentas.
    Transferencia {
        /// Cuenta que paga (y firma).
        de: Hash48,
        /// Cuenta que cobra.
        a: Hash48,
        /// Quanta.
        monto: u64,
        /// Quanta para la federación.
        tarifa: u64,
        /// Tiene que ser el de la cuenta `de`.
        nonce: u64,
    },
    /// Retiro a la cadena base.
    Retiro {
        /// Cuenta que retira (y firma).
        de: Hash48,
        /// Compromiso de la salida que se paga en la cadena base.
        destino: Hash48,
        /// Quanta.
        monto: u64,
        /// Quanta para la federación (y la tarifa de la cadena base).
        tarifa: u64,
        /// Tiene que ser el de la cuenta `de`.
        nonce: u64,
    },
    /// Depósito acreditado por la federación. Vale solo si `origen` ya fue barrido por una
    /// transacción de lote con las confirmaciones de la configuración, que nunca son menos de
    /// [`crate::CONFIRMACIONES_MIN`] (`docs/l2/federada.md` § 5.3).
    Deposito {
        /// Cuenta que recibe.
        a: Hash48,
        /// Salida de la cadena base depositada.
        origen: OutPoint,
        /// Quanta.
        monto: u64,
    },
}

impl Tx {
    /// Codificación canónica: un byte de tipo y los campos de largo fijo, en little-endian.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Tx::Transferencia {
                de,
                a,
                monto,
                tarifa,
                nonce,
            } => [
                &[1u8][..],
                &de.0,
                &a.0,
                &monto.to_le_bytes(),
                &tarifa.to_le_bytes(),
                &nonce.to_le_bytes(),
            ]
            .concat(),
            Tx::Retiro {
                de,
                destino,
                monto,
                tarifa,
                nonce,
            } => [
                &[2u8][..],
                &de.0,
                &destino.0,
                &monto.to_le_bytes(),
                &tarifa.to_le_bytes(),
                &nonce.to_le_bytes(),
            ]
            .concat(),
            Tx::Deposito { a, origen, monto } => [
                &[3u8][..],
                &a.0,
                &origen.txid.0,
                &origen.vout.to_le_bytes(),
                &monto.to_le_bytes(),
            ]
            .concat(),
        }
    }

    /// Cuenta que tiene que firmar, si la hay.
    pub fn firmante(&self) -> Option<Hash48> {
        match self {
            Tx::Transferencia { de, .. } | Tx::Retiro { de, .. } => Some(*de),
            Tx::Deposito { .. } => None,
        }
    }

    /// Lo que se firma: el id de la federación separa una L2 de otra.
    pub fn mensaje(&self, federacion: &Hash48) -> Hash48 {
        tagged(FIRMA, &[&federacion.0, &self.to_bytes()])
    }
}

/// Id de cuenta de una llave híbrida: el mismo `key_hash` de la hoja 0x03.
pub fn id_de(pk: &hybrid::PublicKey) -> Hash48 {
    tagged(tags::POLICY_KEY, &[&pk.schnorr, &pk.mldsa])
}

/// Transacción con su firma. Un depósito no lleva.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Firmada {
    /// La transacción.
    pub tx: Tx,
    /// Llave y firma híbrida de la cuenta que paga.
    pub firma: Option<(hybrid::PublicKey, hybrid::HybridSignature)>,
}

impl Firmada {
    /// Firma `tx` con `sk` para la federación `federacion`.
    pub fn firmar(
        tx: Tx,
        sk: &hybrid::SecretKey,
        federacion: &Hash48,
    ) -> Result<Self, quantic_crypto::CryptoError> {
        let firma = sk.sign(&tx.mensaje(federacion).0)?;
        Ok(Self {
            firma: Some((sk.public(), firma)),
            tx,
        })
    }

    /// Hoja en el árbol de transacciones del lote: cubre también la firma.
    pub fn txid(&self) -> Hash48 {
        let mut b = self.tx.to_bytes();
        if let Some((pk, s)) = &self.firma {
            b.extend_from_slice(&pk.schnorr);
            b.extend_from_slice(&pk.mldsa);
            b.extend_from_slice(&s.schnorr);
            b.extend_from_slice(&s.mldsa);
        }
        tagged(TXID, &[&b])
    }

    /// Comprueba la firma, sin mirar el estado.
    pub fn comprobar_firma(&self, federacion: &Hash48) -> Result<(), TxError> {
        match (self.tx.firmante(), &self.firma) {
            (None, None) => Ok(()),
            (None, Some(_)) => Err(TxError::FirmaDeMas),
            (Some(_), None) => Err(TxError::SinFirma),
            (Some(de), Some((pk, s))) => {
                if id_de(pk) != de {
                    return Err(TxError::LlaveAjena);
                }
                hybrid::verify(pk, &self.tx.mensaje(federacion).0, s)
                    .map_err(|_| TxError::FirmaInvalida)
            }
        }
    }
}

/// Por qué no vale una transacción.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum TxError {
    /// Falta la firma.
    #[error("sin firma")]
    SinFirma,
    /// Un depósito no lleva firma.
    #[error("firma en una transacción que no la lleva")]
    FirmaDeMas,
    /// La llave no es la de la cuenta que paga.
    #[error("la llave no es la de la cuenta")]
    LlaveAjena,
    /// La firma no verifica (otra transacción, otra federación o firma alterada).
    #[error("firma inválida")]
    FirmaInvalida,
    /// El nonce no es el de la cuenta.
    #[error("nonce {dado}, se esperaba {esperado}")]
    Nonce {
        /// El de la transacción.
        dado: u64,
        /// El de la cuenta.
        esperado: u64,
    },
    /// Monto cero.
    #[error("monto cero")]
    MontoCero,
    /// No alcanza el saldo, o la suma desborda o pasa del tope de monedas.
    #[error("saldo insuficiente o monto fuera de rango")]
    Fondos,
    /// Ese depósito ya se acreditó.
    #[error("depósito ya acreditado")]
    DepositoRepetido,
    /// El barrido del depósito no existe o todavía se podría deshacer con una reorganización, y
    /// entonces el usuario podría cobrar además el reembolso.
    #[error("barrido del depósito con {tiene:?} confirmaciones; hacen falta {necesita}")]
    DepositoSinFirmeza {
        /// Confirmaciones del barrido; `None` si el outpoint no está barrido.
        tiene: Option<u32>,
        /// Las que pide la configuración.
        necesita: u32,
    },
}
