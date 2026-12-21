//! Validación de encabezados y bloques.
//!
//! Orden pensado para rechazar barato primero:
//! `check_header` (µs) → `check_block` (sin estado) → `connect_block` (UTXO + firmas en paralelo).
use std::collections::{HashMap, HashSet};

use quantic_crypto::{hash::sha256d, ids};
use quantic_primitives::{
    Amount, Block, BlockHeader, Encodable, Hash48, OutPoint, Transaction, TxOut,
};
use quantic_script::{Leaf, ScriptFlags, verify_input};
use rayon::prelude::*;
use thiserror::Error;

use crate::{
    auxpow::{AuxPowError, check_auxpow},
    blocksize::{block_cost, penalized_subsidy},
    commit_reveal::{self, CommitIndex},
    emission::subsidy,
    fees::split_block_fees,
    params::ChainParams,
    pow::{meets_target, target_from_bits},
    timelock::{self, LockPoint, MtpLookup},
};

/// Máximo adelanto del reloj de un bloque respecto del reloj local: 10 min (S11). Vale desde el
/// bloque `asert_launch_height + 1`; antes, [`MAX_FUTURE_SECS_LAUNCH`].
pub const MAX_FUTURE_SECS: u64 = 600;

/// Máximo adelanto en la fase de arranque de ASERT (bloques 1 a `asert_launch_height`): 2 min.
/// Con vida media de 1 h, un bloque adelantado L segundos baja la dificultad del siguiente
/// `1 − 2^(−L/3600)`: 2,3 % con 120 s (con 600 s serían 10,9 %). Ver
/// `docs/dificultad-inicial.md`.
pub const MAX_FUTURE_SECS_LAUNCH: u64 = 120;

/// Máximo adelanto permitido para un bloque de altura `height`, respecto del reloj local.
pub fn max_future_secs(p: &ChainParams, height: u64) -> u64 {
    if height <= p.asert_launch_height {
        MAX_FUTURE_SECS_LAUNCH
    } else {
        MAX_FUTURE_SECS
    }
}

/// Moneda no gastada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coin {
    /// Salida.
    pub out: TxOut,
    /// Altura en que se creó.
    pub height: u64,
    /// ¿Viene de una coinbase?
    pub coinbase: bool,
}

/// Vista del conjunto UTXO (la implementa `quantic-chainstate`).
pub trait UtxoView {
    /// Moneda, si existe y no está gastada.
    fn coin(&self, op: &OutPoint) -> Option<Coin>;
}

/// Contexto del bloque que se valida.
pub struct BlockContext<'a> {
    /// Parámetros.
    pub params: &'a ChainParams,
    /// Altura del bloque.
    pub height: u64,
    /// Mediana de los 11 tiempos anteriores.
    pub median_time_past: u64,
    /// Reloj local ajustado.
    pub now: u64,
    /// `bits` esperado según ASERT.
    pub expected_bits: u32,
    /// Tarifa base vigente (quanta/vbyte).
    pub base_fee: u64,
    /// (límite duro, zona libre) en bytes.
    pub size_limits: (u64, u64),
    /// Válvula de emergencia activa (habilita hoja B y commit-reveal).
    pub emergency: bool,
    /// Índice de commits (obligatorio si `emergency`).
    pub commits: Option<&'a dyn CommitIndex>,
    /// MTP de los bloques anteriores de la rama, para los bloqueos relativos por tiempo. Sin
    /// él, una entrada con bloqueo por tiempo sobre una moneda de un bloque anterior al padre
    /// hace inválido el bloque.
    pub mtp: Option<&'a dyn MtpLookup>,
}

/// Errores de bloque.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum BlockError {
    /// Dificultad distinta de la esperada.
    #[error("bits incorrectos")]
    BadBits,
    /// Marca de tiempo no posterior a la mediana de los 11 anteriores (inválido siempre).
    #[error("tiempo inválido")]
    BadTime,
    /// Marca de tiempo más adelantada que el reloj local de lo que permite
    /// [`max_future_secs`]. Depende del reloj de cada nodo: **no** hace inválido al bloque
    /// para siempre ni es culpa de quien lo reenvía; se vuelve a intentar más tarde.
    #[error("tiempo demasiado en el futuro")]
    TimeTooNew,
    /// Trabajo insuficiente.
    #[error("prueba de trabajo inválida")]
    BadPow,
    /// AuxPoW inválida.
    #[error("auxpow: {0}")]
    AuxPow(#[from] AuxPowError),
    /// Supera el límite de tamaño.
    #[error("bloque demasiado grande")]
    TooLarge,
    /// Raíz Merkle incorrecta.
    #[error("raíz Merkle incorrecta")]
    BadMerkle,
    /// El testigo de la coinbase no está vacío. El encabezado no lo compromete, así que puede
    /// haberlo puesto cualquiera que reenvíe el bloque: el cuerpo se descarta, el id no se marca.
    #[error("testigo en la coinbase")]
    CoinbaseWitness,
    /// Coinbase ausente, repetida o mal formada.
    #[error("coinbase inválida")]
    BadCoinbase,
    /// Transacción duplicada.
    #[error("transacción duplicada")]
    Duplicate,
    /// Entrada inexistente o ya gastada.
    #[error("entrada faltante o gastada")]
    MissingInput,
    /// Coinbase gastada antes de madurar.
    #[error("coinbase inmadura")]
    Immature,
    /// Montos inválidos.
    #[error("montos inválidos")]
    BadAmounts,
    /// No paga la tarifa base.
    #[error("tarifa por debajo de la base")]
    FeeBelowBase,
    /// Script/firma inválidos.
    #[error("script inválido en tx {0} entrada {1}")]
    Script(usize, usize),
    /// Falta el commit previo exigido por la válvula.
    #[error("falta commit previo")]
    MissingCommit,
    /// Extensiones fuera de los topes (C24): más de 8, `kind` 0 o no estrictamente creciente,
    /// más de 4 096 B de datos, o alguna en una tx de versión 1.
    #[error("extensiones de transacción inválidas")]
    BadExtensions,
    /// Salida de commit mal formada (valor 0 sin `C`, o `C` en una salida con valor).
    #[error("salida de commit mal formada")]
    BadCommitOutput,
    /// Transacción no final: su `lock_time` todavía no llegó.
    #[error("transacción no final")]
    NonFinal,
    /// Una entrada no cumple su bloqueo relativo (`sequence`, BIP-68).
    #[error("bloqueo relativo no cumplido")]
    SequenceLock,
}

impl BlockError {
    /// `true` si el fallo está en datos que el id del bloque no compromete: el bloque honesto
    /// con el mismo id puede ser válido, así que **nunca** se marca inválido por esto (C19).
    pub fn is_uncommitted(&self) -> bool {
        matches!(
            self,
            Self::BadMerkle | Self::CoinbaseWitness | Self::BadPow | Self::AuxPow(_)
        )
    }
}

/// Prueba de trabajo del bloque, directa o fusionada (C5, C6). Aparte de [`check_header`] porque
/// la AuxPoW no entra en el id: hay que mirarla en cada bloque que llega, aunque su encabezado
/// ya se conozca.
pub fn check_pow(b: &Block, params: &ChainParams) -> Result<Hash48, BlockError> {
    let target = target_from_bits(b.header.bits).ok_or(BlockError::BadBits)?;
    let id = ids::block_id(&b.header);
    match &b.aux_pow {
        Some(aux) => check_auxpow(aux, &id, params.auxpow_tag, target)?,
        None => {
            if !meets_target(&sha256d(&b.header.to_bytes()), target) {
                return Err(BlockError::BadPow);
            }
        }
    }
    Ok(id)
}

/// Valida encabezado y prueba de trabajo (directa o fusionada).
pub fn check_header(b: &Block, ctx: &BlockContext<'_>) -> Result<Hash48, BlockError> {
    let h: &BlockHeader = &b.header;
    if h.bits != ctx.expected_bits {
        return Err(BlockError::BadBits);
    }
    if h.time <= ctx.median_time_past {
        return Err(BlockError::BadTime);
    }
    if h.time
        > ctx
            .now
            .saturating_add(max_future_secs(ctx.params, ctx.height))
    {
        return Err(BlockError::TimeTooNew);
    }
    check_pow(b, ctx.params)
}

/// Comprobaciones de una tx sin estado: entradas y salidas no vacías, salidas bien formadas,
/// montos sin desborde y sin entradas repetidas. La usa también la mempool.
pub fn check_tx_basic(tx: &Transaction) -> Result<(), BlockError> {
    if tx.inputs.is_empty() || tx.outputs.is_empty() {
        return Err(BlockError::BadAmounts);
    }
    // C24: el decodificador ya lo exige; esto cubre las tx armadas en memoria.
    if !tx.extensions_well_formed() {
        return Err(BlockError::BadExtensions);
    }
    let mut total = Amount::ZERO;
    for o in &tx.outputs {
        if !o.is_well_formed() {
            return Err(BlockError::BadCommitOutput);
        }
        total = total.checked_add(o.value).ok_or(BlockError::BadAmounts)?;
    }
    let mut seen = HashSet::new();
    for i in &tx.inputs {
        if !seen.insert(i.prevout) {
            return Err(BlockError::Duplicate);
        }
    }
    Ok(())
}

/// Comprobaciones sin estado.
///
/// Primero, que el cuerpo sea el que compromete el encabezado. Cualquier otro fallo hace inválido
/// el id para siempre (C19), y eso solo vale para el cuerpo verdadero: si no, bastaría con mandar
/// el encabezado de un bloque honesto con otro cuerpo para que un nodo lo rechazara.
pub fn check_block(b: &Block, ctx: &BlockContext<'_>) -> Result<(), BlockError> {
    if ids::tx_merkle_root(b) != b.header.merkle_root
        || ids::witness_merkle_root(b) != b.header.witness_root
    {
        return Err(BlockError::BadMerkle);
    }
    // El único testigo que la raíz no cubre es el de la primera tx.
    if b.txs
        .first()
        .is_some_and(|t| t.inputs.iter().any(|i| !i.witness.0.is_empty()))
    {
        return Err(BlockError::CoinbaseWitness);
    }
    // C8 + C23: el costo (bytes, con el mínimo por firma ML-DSA-87) no pasa del límite duro.
    if block_cost(b) > ctx.size_limits.0 {
        return Err(BlockError::TooLarge);
    }
    let Some((cb, rest)) = b.txs.split_first() else {
        return Err(BlockError::BadCoinbase);
    };
    // La coinbase fija la altura en lock_time: su txid es único.
    if !cb.is_coinbase()
        || u64::from(cb.lock_time) != ctx.height
        || rest.iter().any(|t| t.is_coinbase())
    {
        return Err(BlockError::BadCoinbase);
    }
    // Bloqueo absoluto (la coinbase queda exenta: su `lock_time` es la altura).
    if rest
        .iter()
        .any(|t| !timelock::is_final(t, ctx.height, ctx.median_time_past))
    {
        return Err(BlockError::NonFinal);
    }
    let mut txids = HashSet::new();
    for t in &b.txs {
        check_tx_basic(t)?;
        if !txids.insert(ids::txid(t)) {
            return Err(BlockError::Duplicate);
        }
    }
    Ok(())
}

/// Resultado económico de conectar un bloque.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ConnectSummary {
    /// Quanta quemados (tarifa base + penalización por tamaño).
    pub burned: u64,
    /// Propinas cobradas por el minero.
    pub tips: u64,
    /// Entradas gastadas (para el registro de deshacer).
    pub spent: Vec<(OutPoint, Coin)>,
    /// Claves de commit cuyo commit más antiguo consumió este bloque (solo con la válvula).
    pub commits_used: Vec<Hash48>,
}

/// Valida contra el UTXO y verifica todas las firmas. No modifica el estado: devuelve
/// lo gastado para que `quantic-chainstate` lo aplique de forma atómica.
pub fn connect_block(
    b: &Block,
    view: &impl UtxoView,
    ctx: &BlockContext<'_>,
) -> Result<ConnectSummary, BlockError> {
    let mut created: HashMap<OutPoint, Coin> = HashMap::new();
    let mut spent_in_block: HashSet<OutPoint> = HashSet::new();
    let mut summary = ConnectSummary::default();
    // (tarifa, vsize) de cada tx no coinbase: la base se cobra al bloque entero (C10).
    let mut fees: Vec<(u64, u64)> = Vec::with_capacity(b.txs.len());
    // (tx, entrada, salidas gastadas por la tx)
    let mut jobs: Vec<(usize, usize, std::sync::Arc<Vec<TxOut>>)> = Vec::new();
    let flags = ScriptFlags {
        recovery_active: ctx.emergency,
        discourage_unknown_leaf: false,
    };
    let lock_at = LockPoint {
        prev: b.header.prev_block,
        height: ctx.height,
        mtp: ctx.median_time_past,
        lookup: ctx.mtp,
    };

    for (ti, tx) in b.txs.iter().enumerate() {
        let txid = ids::txid(tx);
        if ti > 0 {
            // `check_block` ya lo exige; se repite por si alguien llama solo a `connect_block`.
            if !timelock::is_final(tx, ctx.height, ctx.median_time_past) {
                return Err(BlockError::NonFinal);
            }
            let mut in_sum = Amount::ZERO;
            let mut spent_outs = Vec::with_capacity(tx.inputs.len());
            let mut coin_heights = Vec::with_capacity(tx.inputs.len());
            for inp in &tx.inputs {
                if !spent_in_block.insert(inp.prevout) {
                    return Err(BlockError::MissingInput);
                }
                let coin = created
                    .remove(&inp.prevout)
                    .or_else(|| view.coin(&inp.prevout))
                    .ok_or(BlockError::MissingInput)?;
                if coin.coinbase
                    && ctx.height < coin.height.saturating_add(ctx.params.coinbase_maturity)
                {
                    return Err(BlockError::Immature);
                }
                in_sum = in_sum
                    .checked_add(coin.out.value)
                    .ok_or(BlockError::BadAmounts)?;
                coin_heights.push(coin.height);
                spent_outs.push(coin.out.clone());
                summary.spent.push((inp.prevout, coin));
            }
            if !timelock::sequence_locks_ok(tx, &coin_heights, &lock_at) {
                return Err(BlockError::SequenceLock);
            }
            let out_sum = tx
                .outputs
                .iter()
                .try_fold(Amount::ZERO, |a, o| a.checked_add(o.value))
                .ok_or(BlockError::BadAmounts)?;
            // Ninguna tx puede tener tarifa negativa.
            let fee = in_sum.checked_sub(out_sum).ok_or(BlockError::BadAmounts)?;
            fees.push((fee.0, tx.vsize() as u64));

            if ctx.emergency {
                let idx = ctx.commits.ok_or(BlockError::MissingCommit)?;
                let mut tx_keys: Vec<Hash48> = Vec::new();
                for inp in &tx.inputs {
                    let leaf = inp.witness.0.first().and_then(|l| Leaf::decode(l));
                    if let Some(l) = leaf.filter(Leaf::needs_commit_reveal) {
                        let leaf_hash = l.hash();
                        let key = commit_reveal::commit_key(&leaf_hash);
                        // Un commit cubre todas las entradas de esa hoja en su tx (mismo `C`).
                        if tx_keys.contains(&key) {
                            continue;
                        }
                        // Y sirve para una sola tx: otra revelación de la misma hoja en el bloque
                        // necesitaría el commit siguiente, que el índice aún no ve.
                        if summary.commits_used.contains(&key)
                            || !commit_reveal::check(
                                idx,
                                &txid,
                                &leaf_hash,
                                ctx.height,
                                ctx.params.reveal_delay,
                            )
                        {
                            return Err(BlockError::MissingCommit);
                        }
                        tx_keys.push(key);
                        summary.commits_used.push(key);
                    }
                }
            }
            let shared = std::sync::Arc::new(spent_outs);
            for ii in 0..tx.inputs.len() {
                jobs.push((ti, ii, shared.clone()));
            }
        }
        for (vout, o) in tx.outputs.iter().enumerate() {
            let op = OutPoint {
                txid,
                vout: vout as u32,
            };
            created.insert(
                op,
                Coin {
                    out: o.clone(),
                    height: ctx.height,
                    coinbase: ti == 0,
                },
            );
        }
    }

    // C10 (L2-4): Σ tarifa ≥ base · Σ vsize. Se quema base · Σ vsize exacto, lo mismo que si
    // cada tx pagara lo suyo; una que paga de menos la cubre otra del bloque (su hijo, o el
    // minero con sus propinas).
    let (burn, tips) = split_block_fees(fees, ctx.base_fee).ok_or(BlockError::FeeBelowBase)?;
    summary.burned = burn;
    summary.tips = tips;

    // Firmas en paralelo. Bloque de 8 MB: como mucho ~1 083 firmas ML-DSA-87 con cualquier hoja
    // (C23); 127 ms con 4 núcleos y verificación doble (`docs/benchmarks.md`).
    jobs.par_iter().try_for_each(|(ti, ii, spent)| {
        let tx = b.txs.get(*ti).ok_or(BlockError::Script(*ti, *ii))?;
        verify_input(tx, *ii, spent, flags).map_err(|_| BlockError::Script(*ti, *ii))
    })?;

    // Coinbase: subsidio penalizado por costo (C23) + propinas. La penalización se quema.
    let size = block_cost(b);
    let base_sub = subsidy(ctx.height);
    let sub = penalized_subsidy(base_sub, size, ctx.size_limits.0, ctx.size_limits.1)
        .ok_or(BlockError::TooLarge)?;
    summary.burned = summary.burned.saturating_add(base_sub - sub);
    let cb_out = b
        .txs
        .first()
        .map(|t| t.outputs.iter().map(|o| o.value.0).sum::<u64>())
        .unwrap_or(0);
    if cb_out > sub.saturating_add(summary.tips) {
        return Err(BlockError::BadCoinbase);
    }
    Ok(summary)
}
