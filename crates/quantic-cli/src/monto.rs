//! Montos en QTIC con hasta 8 decimales ↔ quanta (1 QTIC = 100 000 000 quanta). Sin coma
//! flotante: el texto se lee y se escribe dígito a dígito.
use quantic_primitives::Amount;

/// Lee un monto positivo en QTIC: `1`, `0.5`, `12.34567890`. Rechaza signo, exponente, más de 8
/// decimales, cero y más que el tope por transacción del consenso.
pub fn parse_qtic(s: &str) -> Result<u64, String> {
    let err = || format!("monto inválido: «{s}» (use QTIC con hasta 8 decimales, p. ej. 1.5)");
    let (ent, dec) = s.split_once('.').unwrap_or((s, ""));
    if ent.is_empty()
        || !ent.bytes().all(|b| b.is_ascii_digit())
        || !dec.bytes().all(|b| b.is_ascii_digit())
        || dec.len() > 8
        || (s.contains('.') && dec.is_empty())
    {
        return Err(err());
    }
    let ent: u64 = ent.parse().map_err(|_| err())?;
    let frac: u64 = format!("{dec:0<8}").parse().map_err(|_| err())?;
    let q = ent
        .checked_mul(Amount::COIN)
        .and_then(|x| x.checked_add(frac))
        .ok_or_else(err)?;
    if q == 0 {
        return Err("el monto tiene que ser mayor que cero".into());
    }
    if q > Amount::MAX_MONEY.0 {
        return Err(format!(
            "monto mayor que el tope por transacción ({})",
            format_qtic(Amount::MAX_MONEY.0)
        ));
    }
    Ok(q)
}

/// `150000000` → `1.50000000`.
pub fn format_qtic(q: u64) -> String {
    format!("{}.{:08}", q / Amount::COIN, q % Amount::COIN)
}

/// Con signo: `+1.50000000` / `-0.00001000`.
pub fn format_signed(q: i128) -> String {
    let abs = u64::try_from(q.unsigned_abs()).unwrap_or(u64::MAX);
    format!("{}{}", if q < 0 { "-" } else { "+" }, format_qtic(abs))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn lee_montos_exactos() {
        assert_eq!(parse_qtic("1").unwrap(), 100_000_000);
        assert_eq!(parse_qtic("1.5").unwrap(), 150_000_000);
        assert_eq!(parse_qtic("0.00000001").unwrap(), 1);
        assert_eq!(parse_qtic("12.34567890").unwrap(), 1_234_567_890);
        assert_eq!(parse_qtic("30000000").unwrap(), Amount::MAX_MONEY.0);
        for malo in [
            "",
            ".",
            "1.",
            ".5",
            "-1",
            "+1",
            "1e3",
            "0",
            "0.0",
            "1.123456789",
            "1,5",
            " 1",
            "30000000.00000001",
            "99999999999999999999",
        ] {
            assert!(parse_qtic(malo).is_err(), "{malo}");
        }
    }

    #[test]
    fn escribe_montos() {
        assert_eq!(format_qtic(150_000_000), "1.50000000");
        assert_eq!(format_qtic(1), "0.00000001");
        assert_eq!(format_signed(-1_000), "-0.00001000");
        assert_eq!(format_signed(100_000_000), "+1.00000000");
        for q in [1, 99, 100_000_000, 1_234_567_890] {
            assert_eq!(parse_qtic(&format_qtic(q)).unwrap(), q);
        }
    }
}
