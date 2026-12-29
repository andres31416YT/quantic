//! quantic-cli — llama al RPC de quanticd y opera la cartera local.
use std::{
    io::{BufRead, IsTerminal, Write},
    path::PathBuf,
};

use clap::{Parser, Subcommand};
use quantic_cli::{
    cartera::{self, Cartera, Envio},
    htlc,
    monto::{format_qtic, format_signed, parse_qtic},
    nueva,
    rpc::{self, Rpc},
    secreto::{self, FuenteContrasena, FuenteFrase},
};
use quantic_consensus::{ChainParams, Network};
use quantic_wallet::{Wallet, WalletPath, address, builder::commitment};
use serde_json::{Value, json};
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(name = "quantic-cli", version, about = "Cliente de Quantic")]
struct Cli {
    /// Red: mainnet, testnet o regtest. Fija el puerto RPC, la carpeta de la cookie y el HRP
    /// de `address`. Si falta: la del `--hrp` de `address`, o mainnet.
    #[arg(long)]
    network: Option<String>,
    #[command(flatten)]
    r: RpcArgs,
    #[command(subcommand)]
    cmd: Cmd,
}

/// Conexión al RPC del nodo. El token no se acepta como argumento ni del entorno: se ven con
/// `ps` y en `/proc/<pid>/environ`.
#[derive(clap::Args)]
struct RpcArgs {
    /// URL del RPC. Si falta: `http://127.0.0.1:<puerto RPC de la red>` (9734 / 19734 / 29734).
    /// Solo se acepta un nodo de esta máquina (127.0.0.0/8, ::1, localhost) salvo con
    /// `--rpc-remoto-sin-cifrar`.
    #[arg(long)]
    rpc: Option<String>,
    /// Permite un RPC en otra máquina. PELIGRO: va sin cifrar (HTTP): el token y todas las
    /// direcciones de la cartera viajan en claro. Mejor un túnel `ssh -L` hacia 127.0.0.1.
    #[arg(long)]
    rpc_remoto_sin_cifrar: bool,
    /// Lee el token RPC de este archivo (solo Unix, suyo, permisos 0600 o 0400). Si no se pasa
    /// ni esto ni `--pedir-token`: se lee de la cookie `<datadir>/<red>/.cookie`.
    #[arg(long, value_name = "RUTA")]
    token_archivo: Option<PathBuf>,
    /// Pide el token RPC sin eco en la terminal.
    #[arg(long, conflicts_with = "token_archivo")]
    pedir_token: bool,
    /// Carpeta de datos base del nodo (la misma `datadir` de su TOML).
    #[arg(long, default_value = "~/.quantic")]
    datadir: PathBuf,
}

impl RpcArgs {
    /// Cliente RPC de la red `net`. La URL se comprueba antes de pedir o leer el token.
    fn abrir(&self, net: &ChainParams) -> anyhow::Result<Rpc> {
        if std::env::var_os("QUANTIC_RPC_TOKEN").is_some() {
            eprintln!(
                "AVISO: QUANTIC_RPC_TOKEN se ignora (el entorno lo ven otros procesos): use la \
                 cookie del nodo, --token-archivo o --pedir-token, y haga unset QUANTIC_RPC_TOKEN"
            );
        }
        let url = self
            .rpc
            .clone()
            .unwrap_or_else(|| rpc::url_por_defecto(net));
        rpc::comprobar_url(&url, self.rpc_remoto_sin_cifrar)?;
        let token = match (&self.token_archivo, self.pedir_token) {
            (Some(p), _) => {
                let t = secreto::leer_archivo_privado(p)?;
                let t = Zeroizing::new(t.trim().to_string());
                anyhow::ensure!(!t.is_empty(), "{}: el token está vacío", p.display());
                Some(t)
            }
            (None, true) => Some(secreto::pedir_sin_eco(
                "Token RPC (no se muestra): ",
                "--token-archivo <archivo con permisos 0600>",
            )?),
            (None, false) => None,
        };
        Rpc::for_network(
            net,
            Some(url),
            token,
            &self.datadir,
            self.rpc_remoto_sin_cifrar,
        )
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Llama un método RPC con parámetros JSON. `@archivo` pasa el contenido del archivo como
    /// texto (para datos grandes, como un checkpoint firmado de ~480 KB en hex).
    Rpc { method: String, params: Vec<String> },
    /// Crea una cartera nueva y muestra la frase de 24 palabras para anotarla en papel. Solo en
    /// una terminal: con la salida redirigida (archivo, tubería, registro) se niega. Después
    /// borra la pantalla y pide 3 palabras al azar para comprobar que quedó bien anotada.
    NewWallet {
        /// En vez de mostrarla, escribe la frase en este archivo NUEVO con permisos 0600 (solo
        /// Unix; no pisa uno que exista). Quien lea el archivo controla los fondos: es para
        /// pruebas o para pasarla a un medio seguro.
        #[arg(long, value_name = "RUTA")]
        archivo: Option<PathBuf>,
    },
    /// Muestra la dirección `index` de una frase (pedida sin eco, o de `--frase-archivo`).
    /// Ruta `m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/…/"0"/índice` (SLIP-0027, `docs/cartera.md`);
    /// la moneda sale de la red (`--network` o `--hrp`: 1364478275 en mainnet, 1 en testnet y
    /// regtest). La ruta se imprime en stderr y la dirección en stdout. Consulta al nodo (como los
    /// comandos de cartera) si la dirección ya recibió fondos, y lo avisa: reutilizarla enlaza los
    /// pagos.
    Address {
        #[arg(long, default_value_t = 0)]
        index: u32,
        #[arg(long, default_value_t = 0)]
        account: u32,
        /// HRP: qt, tqt o rqt. Si falta, el de `--network`. Si no coincide con `--network`, falla.
        #[arg(long)]
        hrp: Option<String>,
        /// Lista N direcciones desde `--index`, una por línea: índice, dirección y si ya
        /// recibió fondos (hasta 1000; con `--exportar`, hasta 100 000).
        #[arg(long, value_name = "N")]
        listar: Option<u32>,
        /// Con `--listar`: escribe las direcciones en este archivo NUEVO (JSON, sin secretos:
        /// red, cuenta, rama, índice y dirección; permisos 0600 en Unix), para importarlas en un
        /// nodo de solo vigilancia con `importaddresses`. No consulta al nodo.
        #[arg(long, value_name = "RUTA", requires = "listar")]
        exportar: Option<PathBuf>,
        /// Con `--exportar`: la rama de cambio (1) en vez de la de recepción (0).
        #[arg(long, requires = "exportar")]
        rama_cambio: bool,
        /// No consulta al nodo (sin saber si la dirección ya recibió fondos).
        #[arg(long)]
        sin_nodo: bool,
        #[command(flatten)]
        s: FraseArgs,
    },
    /// Saldo de la cartera: confirmado (gastable), inmaduro (coinbase de
    /// menos de 100 bloques) y sin confirmar (neto de la mempool).
    Saldo {
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Monedas de la cartera, confirmadas y en la mempool.
    ListarUtxo {
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Transacciones que pagan a la cartera o gastan sus monedas.
    Historial {
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Envía `monto` QTIC (hasta 8 decimales) a una dirección de la red, o a varias en una sola
    /// tx con `--a dirección=monto` (repetido) o `--csv archivo` (`dirección,monto` por línea).
    /// Muestra el resumen y pide confirmación («si») antes de enviar.
    Enviar {
        /// Destino (con `monto`). Para varios, `--a` o `--csv`.
        #[arg(required_unless_present_any = ["a", "csv"], requires = "monto")]
        destino: Option<String>,
        /// Monto en QTIC.
        #[arg(requires = "destino")]
        monto: Option<String>,
        /// Otro destino: `dirección=monto` (se puede repetir).
        #[arg(long, value_name = "DIRECCIÓN=MONTO", conflicts_with = "destino")]
        a: Vec<String>,
        /// Destinos de un CSV: `dirección,monto` por línea (hasta 1000; `#` comenta).
        #[arg(long, value_name = "RUTA", conflicts_with = "destino")]
        csv: Option<PathBuf>,
        /// Tarifa total en quanta por vbyte (base + propina). Si falta: la de `estimatefee 6`
        /// o, sin datos, la mínima. Nunca menos que la mínima.
        #[arg(long)]
        tarifa: Option<u64>,
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Intercambios atómicos QTIC↔BTC con un HTLC (ver docs/intercambio-btc.md).
    Htlc {
        #[command(subcommand)]
        accion: HtlcCmd,
    },
    /// Genera un usuario para el RPC del nodo (`rpcauth`): una contraseña al azar y la línea
    /// `usuario:sal$hmac` para la configuración (el nodo guarda solo el HMAC-SHA256, nunca la
    /// contraseña). Sin red.
    Rpcauth {
        /// Nombre del usuario (sin `:`).
        usuario: String,
        /// Escribe la contraseña en este archivo NUEVO 0600 (solo Unix) en vez de mostrarla.
        #[arg(long, value_name = "RUTA")]
        contrasena_archivo: Option<PathBuf>,
    },
    /// Firma un QPSBT (de `createqpsbt` en un nodo de solo vigilancia) **sin conectarse a
    /// nada**. Comprueba el valor de cada entrada con su tx anterior, muestra entradas,
    /// salidas, tarifa total y tamaño (unos 7 KB por entrada) y pide «si». Escribe la tx
    /// firmada en hex (en `--salida` o en stdout), para enviarla con `rpc sendrawtransaction`.
    Firmar {
        /// Archivo con el QPSBT en hex.
        archivo: PathBuf,
        /// Escribe la tx firmada en este archivo NUEVO (no pisa uno que exista).
        #[arg(long, value_name = "RUTA")]
        salida: Option<PathBuf>,
        /// Direcciones por rama en que se buscan las entradas sin ruta.
        #[arg(long, default_value_t = 1_000, value_name = "N")]
        buscar: u32,
        /// Tarifa máxima en quanta/vB: por encima no se firma.
        #[arg(long, default_value_t = cartera::TASA_MAXIMA_POR_DEFECTO, value_name = "Q")]
        tarifa_maxima: u64,
        #[command(flatten)]
        c: CarteraArgs,
    },
}

/// De dónde salen la frase y la contraseña BIP-39. Por defecto, la frase se pide sin eco en la
/// terminal y no hay contraseña.
#[derive(clap::Args)]
struct FraseArgs {
    /// Lee la frase de este archivo (solo Unix). Tiene que ser suyo y con permisos 0600 (o
    /// 0400); si no, se niega.
    #[arg(long, value_name = "RUTA")]
    frase_archivo: Option<PathBuf>,
    /// SOLO PARA PRUEBAS: lee la frase de QUANTIC_MNEMONIC (con un aviso). El entorno lo ven
    /// los procesos hijos y /proc/<pid>/environ.
    #[arg(long, conflicts_with = "frase_archivo")]
    frase_del_entorno_para_pruebas: bool,
    /// Pide la contraseña BIP-39 (la «palabra 25») sin eco. Otra contraseña da otra cartera.
    #[arg(long)]
    contrasena: bool,
    /// Lee la contraseña BIP-39 de este archivo (solo Unix, permisos 0600 o 0400).
    #[arg(long, value_name = "RUTA", conflicts_with = "contrasena")]
    contrasena_archivo: Option<PathBuf>,
}

impl FraseArgs {
    fn fuente(&self) -> FuenteFrase {
        match (&self.frase_archivo, self.frase_del_entorno_para_pruebas) {
            (Some(p), _) => FuenteFrase::Archivo(p.clone()),
            (None, true) => FuenteFrase::EntornoDePruebas,
            (None, false) => FuenteFrase::Terminal,
        }
    }

    fn fuente_contrasena(&self) -> FuenteContrasena {
        match (&self.contrasena_archivo, self.contrasena) {
            (Some(p), _) => FuenteContrasena::Archivo(p.clone()),
            (None, true) => FuenteContrasena::Terminal,
            (None, false) => FuenteContrasena::Ninguna,
        }
    }

    /// Frase y contraseña, borradas de la memoria al soltarlas. Nunca se imprimen.
    fn leer(&self) -> anyhow::Result<(Zeroizing<String>, Zeroizing<String>)> {
        let f = secreto::frase(&self.fuente())?;
        let c = secreto::contrasena(&self.fuente_contrasena())?;
        Ok((f, c))
    }
}

/// Pasos de un intercambio con HTLC.
#[derive(Subcommand)]
enum HtlcCmd {
    /// Genera la preimagen (32 bytes al azar) en un archivo NUEVO 0600 (solo Unix) y muestra su
    /// SHA-256 (el `H` que va en los dos HTLC). Solo la genera quien inicia el intercambio.
    Secreto {
        /// Archivo de la preimagen (no debe existir).
        #[arg(long, value_name = "RUTA")]
        archivo: PathBuf,
    },
    /// Muestra el hash de la llave de política de esta cartera en una ruta: lo que se le pasa a
    /// la otra parte (`--receptor` o `--emisor`). Sin red.
    Llave {
        /// Índice de la llave (use uno que no tenga otro uso; mejor en una cuenta aparte).
        #[arg(long)]
        indice: u32,
        /// En la rama de cambio.
        #[arg(long)]
        rama_cambio: bool,
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Arma el HTLC (sin llaves): dirección a la que el emisor paga y archivo para las dos
    /// partes. Consulta la altura al nodo: `--vence` tiene que dejar más de max_reorg_depth
    /// bloques (avisa por debajo de 720, 24 h).
    Crear {
        /// Hash de llave del que cobra con la preimagen.
        #[arg(long)]
        receptor: String,
        /// Hash de llave del que se reembolsa al vencer.
        #[arg(long)]
        emisor: String,
        /// SHA-256 de la preimagen (64 hex).
        #[arg(long)]
        hash: String,
        /// Altura desde la que vale el reembolso.
        #[arg(long)]
        vence: u64,
        /// Archivo del HTLC (nuevo).
        #[arg(long, value_name = "RUTA")]
        salida: PathBuf,
    },
    /// Cobra con la preimagen (la publica). Exige que la salida tenga max_reorg_depth + 1
    /// confirmaciones.
    Cobrar {
        /// Archivo del HTLC.
        archivo: PathBuf,
        /// Salida que paga al HTLC: txid:n.
        #[arg(long)]
        utxo: String,
        /// Archivo con la preimagen (de `htlc secreto` o de `htlc extraer-preimagen`).
        #[arg(long, value_name = "RUTA")]
        preimagen_archivo: PathBuf,
        /// Dirección a la que va lo cobrado.
        #[arg(long)]
        a: String,
        #[command(flatten)]
        g: GastoHtlcArgs,
    },
    /// Recupera la salida después del vencimiento.
    Reembolsar {
        /// Archivo del HTLC.
        archivo: PathBuf,
        /// Salida que paga al HTLC: txid:n.
        #[arg(long)]
        utxo: String,
        /// Dirección a la que vuelve.
        #[arg(long)]
        a: String,
        #[command(flatten)]
        g: GastoHtlcArgs,
    },
    /// Saca la preimagen de la tx que cobró el HTLC y la guarda en un archivo NUEVO 0600 (solo
    /// Unix).
    ExtraerPreimagen {
        /// Archivo del HTLC.
        archivo: PathBuf,
        /// Txid del cobro (en la mempool, con txindex o con `--bloque`).
        #[arg(long, conflicts_with = "hex")]
        tx: Option<String>,
        /// Bloque que contiene la tx.
        #[arg(long, requires = "tx")]
        bloque: Option<String>,
        /// La tx en hex, sin consultar al nodo.
        #[arg(long, required_unless_present = "tx")]
        hex: Option<String>,
        /// Archivo de la preimagen (no debe existir).
        #[arg(long, value_name = "RUTA")]
        salida: PathBuf,
    },
}

/// Llave y tarifa de un cobro o reembolso.
#[derive(clap::Args)]
struct GastoHtlcArgs {
    /// Índice de la llave de esta cartera (el de `htlc llave`).
    #[arg(long)]
    indice: u32,
    /// La llave está en la rama de cambio.
    #[arg(long)]
    rama_cambio: bool,
    /// Tasa en quanta por vbyte. Si falta: la estimada, nunca menos que la mínima.
    #[arg(long)]
    tarifa: Option<u64>,
    #[command(flatten)]
    c: CarteraArgs,
}

#[derive(clap::Args)]
struct CarteraArgs {
    /// Cuenta (la misma de `address --account`).
    #[arg(long, default_value_t = 0)]
    cuenta: u32,
    /// Salida en JSON (para scripts).
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    s: FraseArgs,
}

/// Red pedida: `--network`, o la del `--hrp` (para que `address --hrp rqt` siga sirviendo sola),
/// o mainnet. Si las dos están y no coinciden, falla. En testnet avisa por stderr que sus monedas
/// no valen nada; stdout no cambia.
fn pick_network(network: Option<&str>, hrp: Option<&str>) -> anyhow::Result<ChainParams> {
    let by_name = match network {
        Some(n) => Some(ChainParams::from_name(n).ok_or_else(|| {
            anyhow::anyhow!("red desconocida: {n} (use mainnet, testnet o regtest)")
        })?),
        None => None,
    };
    let by_hrp = match hrp {
        Some(h) => Some(
            Network::ALL
                .into_iter()
                .map(ChainParams::for_network)
                .find(|p| p.hrp == h)
                .ok_or_else(|| anyhow::anyhow!("hrp desconocido: {h} (use qt, tqt o rqt)"))?,
        ),
        None => None,
    };
    let params = match (by_name, by_hrp) {
        (Some(a), Some(b)) if a.network != b.network => anyhow::bail!(
            "--hrp {} es de {}, pero --network es {}",
            b.hrp,
            b.network.name(),
            a.network.name()
        ),
        (Some(p), _) | (None, Some(p)) => p,
        (None, None) => ChainParams::mainnet(),
    };
    if params.network == Network::Testnet {
        eprintln!("{}", quantic_wallet::AVISO_TESTNET);
    }
    Ok(params)
}

/// Parámetros de `rpc`: cada uno se lee como JSON (números, `true`, listas…) y, si no es JSON
/// válido, como texto. `@archivo` pasa el contenido del archivo como texto, sin espacios ni
/// saltos de línea a los costados.
fn parse_params(params: &[String]) -> anyhow::Result<Vec<Value>> {
    params
        .iter()
        .map(|p| match p.strip_prefix('@') {
            Some(f) => std::fs::read_to_string(f)
                .map(|t| json!(t.trim()))
                .map_err(|e| anyhow::anyhow!("no se pudo leer {f}: {e}")),
            None => Ok(serde_json::from_str(p).unwrap_or(json!(p))),
        })
        .collect()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Rpc { method, params } => {
            let net = pick_network(cli.network.as_deref(), None)?;
            let rpc = cli.r.abrir(&net)?;
            let resp = rpc.call_raw(&method, parse_params(&params)?).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Cmd::NewWallet { archivo } => new_wallet(archivo)?,
        Cmd::Address {
            index,
            account,
            hrp,
            listar,
            exportar,
            rama_cambio,
            sin_nodo,
            s,
        } => {
            let params = pick_network(cli.network.as_deref(), hrp.as_deref())?;
            let cuantas = listar.unwrap_or(1);
            let tope = if exportar.is_some() { 100_000 } else { 1_000 };
            anyhow::ensure!(
                (1..=tope).contains(&cuantas),
                "--listar va de 1 a {tope}{}",
                if exportar.is_some() {
                    ""
                } else {
                    " (con --exportar, hasta 100000)"
                }
            );
            if let Some(f) = &exportar
                && f.exists()
            {
                anyhow::bail!("{} ya existe: no se pisa", f.display());
            }
            // La frase y la cartera se sueltan (y se borran) antes de consultar al nodo.
            let filas = {
                let (frase, contrasena) = s.leer()?;
                let w = Wallet::from_mnemonic(&frase, &contrasena)?;
                (0..cuantas)
                    .map(|i| {
                        let idx = index
                            .checked_add(i)
                            .ok_or_else(|| anyhow::anyhow!("índice fuera de rango"))?;
                        let path = if rama_cambio {
                            WalletPath::change(params.bip44_coin_type, account, idx)?
                        } else {
                            WalletPath::receive(params.bip44_coin_type, account, idx)?
                        };
                        // Hoja de recuperación estándar de la red (S6).
                        let c = commitment(&w.keys(&path, params.recovery_params)?);
                        let a = address::encode(params.hrp, &c)
                            .ok_or_else(|| anyhow::anyhow!("hrp inválido"))?;
                        Ok((idx, path, a, c))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?
            };
            if let Some(f) = exportar {
                let lista: Vec<Value> = filas
                    .iter()
                    .map(|(idx, _, a, _)| {
                        json!({ "index": idx, "change": u32::from(rama_cambio), "address": a })
                    })
                    .collect();
                let doc = json!({
                    "quantic_direcciones": 1,
                    "network": params.network.name(),
                    "account": account,
                    "change": u32::from(rama_cambio),
                    "addresses": lista,
                });
                escribir_nuevo(&f, &format!("{}\n", serde_json::to_string_pretty(&doc)?))?;
                eprintln!(
                    "{} direcciones de la rama {} (índices {}…{}) en {}. Sin secretos: impórtelas \
                     en el nodo con importaddresses",
                    filas.len(),
                    if rama_cambio {
                        "de cambio"
                    } else {
                        "de recepción"
                    },
                    index,
                    filas.last().map_or(index, |f| f.0),
                    f.display()
                );
                return Ok(());
            }
            let recibieron = if sin_nodo {
                None
            } else {
                let cs: Vec<_> = filas.iter().map(|f| f.3).collect();
                let r = match cli.r.abrir(&params) {
                    Ok(rpc) => cartera::recibieron(&rpc, &cs).await,
                    Err(e) => Err(e),
                };
                match r {
                    Ok(u) => Some(u),
                    Err(e) => {
                        eprintln!(
                            "no se pudo consultar al nodo ({e}): no se sabe si ya recibió \
                             fondos (--sin-nodo para no consultarlo)"
                        );
                        None
                    }
                }
            };
            let estado = |c| cartera::estado_direccion(recibieron.as_ref().map(|u| u.contains(c)));
            match listar {
                // stdout solo con la dirección, para los scripts; la ruta y el estado a stderr.
                None => {
                    let (_, path, a, c) = &filas[0];
                    eprintln!("{path}");
                    if recibieron.is_some() {
                        eprintln!("{}", estado(c));
                    }
                    println!("{a}");
                }
                Some(_) => {
                    eprintln!("{}", filas[0].1);
                    for (idx, _, a, c) in &filas {
                        println!("{idx:>5}  {a}  {}", estado(c));
                    }
                }
            }
        }
        Cmd::Saldo { c } => cartera_cmd(Accion::Saldo, c, cli.network, &cli.r).await?,
        Cmd::ListarUtxo { c } => cartera_cmd(Accion::ListarUtxo, c, cli.network, &cli.r).await?,
        Cmd::Historial { c } => cartera_cmd(Accion::Historial, c, cli.network, &cli.r).await?,
        Cmd::Enviar {
            destino,
            monto,
            a,
            csv,
            tarifa,
            c,
        } => {
            let destinos = match (destino, monto) {
                (Some(d), Some(m)) => {
                    vec![(d, parse_qtic(&m).map_err(|e| anyhow::anyhow!(e))?)]
                }
                _ => {
                    let texto = match &csv {
                        Some(p) => Some(std::fs::read_to_string(p).map_err(|e| {
                            anyhow::anyhow!("no se pudo leer {}: {e}", p.display())
                        })?),
                        None => None,
                    };
                    cartera::leer_destinos(&a, texto.as_deref())?
                }
            };
            anyhow::ensure!(!destinos.is_empty(), "sin destinos");
            let a = Accion::Enviar { destinos, tarifa };
            cartera_cmd(a, c, cli.network, &cli.r).await?
        }
        Cmd::Rpcauth {
            usuario,
            contrasena_archivo,
        } => rpcauth(&usuario, contrasena_archivo.as_deref())?,
        Cmd::Htlc { accion } => htlc_cmd(accion, cli.network, &cli.r).await?,
        Cmd::Firmar {
            archivo,
            salida,
            buscar,
            tarifa_maxima,
            c,
        } => firmar(
            &archivo,
            salida.as_deref(),
            buscar,
            tarifa_maxima,
            c,
            cli.network,
        )?,
    }
    Ok(())
}

/// Lee un archivo de HTLC (tope de 64 KiB).
fn leer_htlc(p: &std::path::Path, net: &ChainParams) -> anyhow::Result<htlc::Htlc> {
    let t = leer_chico(p, 64 * 1024)?;
    let v: Value = serde_json::from_str(&t)
        .map_err(|e| anyhow::anyhow!("{}: no es JSON ({e})", p.display()))?;
    htlc::Htlc::from_json(net, &v)
}

/// Lee un archivo de texto de hasta `max` bytes.
fn leer_chico(p: &std::path::Path, max: u64) -> anyhow::Result<String> {
    use std::io::Read;
    let mut t = String::new();
    std::fs::File::open(p)
        .map_err(|e| anyhow::anyhow!("no se pudo abrir {}: {e}", p.display()))?
        .take(max + 1)
        .read_to_string(&mut t)?;
    if t.len() as u64 > max {
        anyhow::bail!("{} pasa de {max} bytes", p.display());
    }
    Ok(t)
}

/// Pide «si» después de un resumen ya mostrado.
fn pedir_si(que: &str) -> anyhow::Result<bool> {
    eprint!("¿{que}? Escriba «si» para confirmar: ");
    let mut l = String::new();
    std::io::stdin().lock().read_line(&mut l)?;
    let r = l.trim().to_lowercase();
    Ok(r == "si" || r == "sí")
}

async fn htlc_cmd(accion: HtlcCmd, network: Option<String>, r: &RpcArgs) -> anyhow::Result<()> {
    let net = pick_network(network.as_deref(), None)?;
    match accion {
        HtlcCmd::Secreto { archivo } => {
            let pre = Zeroizing::new(quantic_crypto::rng::array::<32>()?);
            quantic_cli::secreto::escribir_archivo_privado_nuevo(
                &archivo,
                &format!("{}\n", hex::encode(*pre)),
            )?;
            println!(
                "hash_sha256: {}",
                hex::encode(quantic_crypto::hash::sha256(&*pre))
            );
            eprintln!(
                "Preimagen en {} (0600). No la comparta: quien la tiene cobra los dos HTLC.",
                archivo.display()
            );
        }
        HtlcCmd::Llave {
            indice,
            rama_cambio,
            c,
        } => {
            let w = {
                let (frase, contrasena) = c.s.leer()?;
                Wallet::from_mnemonic(&frase, &contrasena)?
            };
            let k = htlc::llave_de_cartera(&w, &net, c.cuenta, rama_cambio, indice)?;
            println!("{}", htlc::llave(&k.hybrid.public()));
        }
        HtlcCmd::Crear {
            receptor,
            emisor,
            hash,
            vence,
            salida,
        } => {
            let h = htlc::Htlc::new(&hash, vence, &receptor, &emisor)?;
            let rpc = r.abrir(&net)?;
            let punta = htlc::punta(&rpc).await?;
            if let Some(a) = htlc::comprobar_vence(&net, h.vence, punta)? {
                eprintln!("{a}");
            }
            let v = h.to_json(&net)?;
            escribir_nuevo(&salida, &format!("{}\n", serde_json::to_string_pretty(&v)?))?;
            println!("{}", v["address"].as_str().unwrap_or(""));
            eprintln!(
                "HTLC en {} (vence en la altura {}, punta {punta}). La otra parte tiene que \
                 llegar a la misma dirección con los mismos datos antes de pagar.",
                salida.display(),
                h.vence
            );
        }
        HtlcCmd::Cobrar {
            archivo,
            utxo,
            preimagen_archivo,
            a,
            g,
        } => {
            let h = leer_htlc(&archivo, &net)?;
            let pre = htlc::preimagen(&leer_chico(&preimagen_archivo, 1024)?)?;
            gasto_htlc(&net, r, &h, htlc::Rama::Cobro(pre), &utxo, &a, g).await?;
        }
        HtlcCmd::Reembolsar {
            archivo,
            utxo,
            a,
            g,
        } => {
            let h = leer_htlc(&archivo, &net)?;
            gasto_htlc(&net, r, &h, htlc::Rama::Reembolso, &utxo, &a, g).await?;
        }
        HtlcCmd::ExtraerPreimagen {
            archivo,
            tx,
            bloque,
            hex,
            salida,
        } => {
            let h = leer_htlc(&archivo, &net)?;
            if salida.exists() {
                anyhow::bail!("{} ya existe: no se pisa", salida.display());
            }
            let pre = match (tx, hex) {
                (Some(t), _) => {
                    let rpc = r.abrir(&net)?;
                    htlc::extraer(&rpc, &h, &t, bloque.as_deref()).await?
                }
                (None, Some(x)) => h
                    .extraer_preimagen(&htlc::decodificar_tx(&x)?)?
                    .ok_or_else(|| anyhow::anyhow!("la tx no cobra este HTLC con la preimagen"))?,
                (None, None) => anyhow::bail!("falta --tx o --hex"),
            };
            quantic_cli::secreto::escribir_archivo_privado_nuevo(
                &salida,
                &format!("{}\n", hex::encode(pre)),
            )?;
            eprintln!(
                "Preimagen (comprobada contra el hash del HTLC) en {}.",
                salida.display()
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn gasto_htlc(
    net: &ChainParams,
    r: &RpcArgs,
    h: &htlc::Htlc,
    rama: htlc::Rama,
    utxo: &str,
    a: &str,
    g: GastoHtlcArgs,
) -> anyhow::Result<()> {
    let utxo = htlc::outpoint(utxo)?;
    cartera::decodificar_destino(net, a)?;
    let rpc = r.abrir(net)?;
    let k = {
        let (frase, contrasena) = g.c.s.leer()?;
        let w = Wallet::from_mnemonic(&frase, &contrasena)?;
        htlc::llave_de_cartera(&w, net, g.c.cuenta, g.rama_cambio, g.indice)?
    };
    let que = match rama {
        htlc::Rama::Cobro(_) => "Cobro",
        htlc::Rama::Reembolso => "Reembolso",
    };
    let gasto = htlc::preparar(&rpc, net, h, &rama, utxo, a, g.tarifa, &k.hybrid).await?;
    eprintln!("{que} del HTLC (red {}):", net.network.name());
    eprintln!(
        "  salida:   {}:{} ({} QTIC)",
        utxo.txid,
        utxo.vout,
        format_qtic(gasto.valor)
    );
    eprintln!(
        "  a:        {} QTIC a {}",
        format_qtic(gasto.tx.outputs[0].value.0),
        gasto.destino
    );
    eprintln!(
        "  tarifa:   {} QTIC ({} quanta/vB × {} vB)",
        format_qtic(gasto.tarifa),
        gasto.tasa,
        gasto.tx.vsize()
    );
    if matches!(rama, htlc::Rama::Cobro(_)) {
        eprintln!("  OJO: cobrar publica la preimagen; con ella la otra parte cobra en Bitcoin.");
    }
    if let Some(a) = &gasto.aviso {
        eprintln!("  {a}");
    }
    if !pedir_si("Enviar")? {
        anyhow::bail!("cancelado: no se envió nada");
    }
    println!("{}", htlc::enviar(&rpc, &gasto).await?);
    Ok(())
}

/// Línea `rpcauth` (`usuario:sal$hmac`, HMAC-SHA256 de la contraseña con la sal como clave), el
/// formato de Bitcoin Core que lee el nodo.
fn rpcauth_line(usuario: &str, sal: &str, contrasena: &str) -> String {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(sal.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC acepta cualquier clave"));
    m.update(contrasena.as_bytes());
    format!("{usuario}:{sal}${}", hex::encode(m.finalize().into_bytes()))
}

/// `rpcauth`: contraseña de 32 bytes al azar y sal de 16, de la fuente segura del sistema.
fn rpcauth(usuario: &str, archivo: Option<&std::path::Path>) -> anyhow::Result<()> {
    anyhow::ensure!(
        !usuario.is_empty() && !usuario.contains(':') && usuario != "__cookie__",
        "usuario inválido (sin «:» y distinto de __cookie__)"
    );
    let sal = hex::encode(quantic_crypto::rng::array::<16>()?);
    let contrasena = Zeroizing::new(hex::encode(quantic_crypto::rng::array::<32>()?));
    let linea = rpcauth_line(usuario, &sal, &contrasena);
    // Primero el archivo: si falla (ya existe), no se muestra una línea sin su contraseña.
    if let Some(p) = archivo {
        quantic_cli::secreto::escribir_archivo_privado_nuevo(p, &format!("{}\n", *contrasena))?;
    }
    println!("rpcauth = [\"{linea}\"]");
    match archivo {
        Some(p) => eprintln!("Contraseña de {usuario} en {} (0600).", p.display()),
        None => {
            println!("contraseña de {usuario}: {}", *contrasena);
            eprintln!("Guárdela: no se puede recuperar (el nodo solo guarda el HMAC).");
        }
    }
    Ok(())
}

/// Crea `path` (que no debe existir) con `contenido`; en Unix con permisos 0600: no hay secretos,
/// pero la lista de direcciones dice qué fondos son de quién.
fn escribir_nuevo(path: &std::path::Path, contenido: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(path)
        .map_err(|e| anyhow::anyhow!("no se pudo crear {} ({e})", path.display()))?;
    f.write_all(contenido.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

/// Tope del archivo QPSBT (en hex).
const MAX_QPSBT_HEX: u64 = 64 * 1024 * 1024;

/// `firmar`: sin red. Lee y comprueba el QPSBT, muestra el resumen, pide «si» y firma.
fn firmar(
    archivo: &std::path::Path,
    salida: Option<&std::path::Path>,
    buscar: u32,
    tasa_maxima: u64,
    args: CarteraArgs,
    network: Option<String>,
) -> anyhow::Result<()> {
    use std::io::Read;
    let net = pick_network(network.as_deref(), None)?;
    let mut texto = String::new();
    std::fs::File::open(archivo)
        .map_err(|e| anyhow::anyhow!("no se pudo abrir {}: {e}", archivo.display()))?
        .take(MAX_QPSBT_HEX + 1)
        .read_to_string(&mut texto)?;
    if texto.len() as u64 > MAX_QPSBT_HEX {
        anyhow::bail!("el QPSBT pasa de {MAX_QPSBT_HEX} bytes");
    }
    let q = quantic_wallet::qpsbt::Qpsbt::from_hex(&texto, net.magic)?;
    if let Some(s) = salida
        && s.exists()
    {
        anyhow::bail!("{} ya existe: no se pisa", s.display());
    }
    let mut w = {
        let (frase, contrasena) = args.s.leer()?;
        Cartera::new(net.clone(), &frase, &contrasena, args.cuenta)?
    };
    let f = w.preparar_qpsbt(q, buscar)?;
    f.comprobar(tasa_maxima)?;
    eprintln!("Resumen de la firma (red {}):", net.network.name());
    eprintln!(
        "  entradas: {} por {} QTIC (valores comprobados con sus tx anteriores)",
        f.rutas.len(),
        format_qtic(f.entradas)
    );
    for (dir, v, propia) in &f.salidas {
        let marca = match propia {
            Some(true) => "  (cambio: de esta cartera)",
            Some(false) => "  (de esta cartera)",
            None => "",
        };
        eprintln!("  salida:   {} QTIC a {dir}{marca}", format_qtic(*v));
    }
    eprintln!(
        "  tarifa:   {} QTIC ({} quanta/vB × {} vB)",
        format_qtic(f.tarifa),
        f.tasa,
        f.vsize
    );
    eprintln!(
        "  tamaño:   {} bytes firmada (unos 7 KB por entrada: firmas poscuánticas)",
        f.q.size_estimada()
    );
    eprint!("¿Firmar? Escriba «si» para confirmar: ");
    let mut l = String::new();
    std::io::stdin().lock().read_line(&mut l)?;
    let r = l.trim().to_lowercase();
    if r != "si" && r != "sí" {
        anyhow::bail!("cancelado: no se firmó nada");
    }
    let tx = w.firmar_qpsbt(&f)?;
    let hex_tx = hex::encode(quantic_primitives::Encodable::to_bytes(&tx));
    match salida {
        Some(s) => {
            use std::io::Write;
            let mut fh = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(s)
                .map_err(|e| anyhow::anyhow!("no se pudo crear {}: {e}", s.display()))?;
            writeln!(fh, "{hex_tx}")?;
            eprintln!(
                "Tx firmada en {} (txid {}). Envíela con: quantic-cli rpc sendrawtransaction <hex>",
                s.display(),
                quantic_crypto::ids::txid(&tx)
            );
        }
        None => println!("{hex_tx}"),
    }
    Ok(())
}

/// `new-wallet`: con `--archivo`, la frase va a un archivo nuevo 0600; si no, solo a una
/// terminal, y después se comprueban 3 palabras al azar.
fn new_wallet(archivo: Option<PathBuf>) -> anyhow::Result<()> {
    if let Some(p) = archivo {
        let (_, frase) = Wallet::generate()?;
        let mut linea = Zeroizing::new(frase.to_string());
        linea.push('\n');
        secreto::escribir_archivo_privado_nuevo(&p, &linea)?;
        eprintln!(
            "Frase de 24 palabras escrita en {} (permisos 0600). Quien lea ese archivo controla \
             los fondos: páselo a papel o a un medio seguro y bórrelo (shred -u).",
            p.display()
        );
        return Ok(());
    }
    if !std::io::stdout().is_terminal() {
        anyhow::bail!(
            "new-wallet no escribe la frase en una salida redirigida (archivo, tubería o \
             registro): ahí quedaría guardada en claro. Ejecútelo en una terminal y anótela en \
             papel, o use --archivo <ruta> (archivo nuevo con permisos 0600)"
        );
    }
    let (_, frase) = Wallet::generate()?;
    eprintln!(
        "Anote estas 24 palabras EN PAPEL, en orden. Son la única copia: quien las tenga \
         controla los fondos. No las fotografíe, no las copie al portapapeles ni redirija esta \
         salida a un archivo."
    );
    {
        let mut out = std::io::stdout().lock();
        for (i, w) in frase.split_whitespace().enumerate() {
            writeln!(out, "{:>4}. {w}", i + 1)?;
        }
        out.flush()?;
    }
    secreto::pedir_sin_eco(
        "Pulse Enter cuando la haya anotado (se borrará la pantalla): ",
        "una terminal",
    )?;
    // Borra la pantalla y el historial de desplazamiento de la terminal.
    print!("\x1b[2J\x1b[3J\x1b[H");
    std::io::stdout().flush()?;
    eprintln!(
        "Compruebe lo que anotó: escriba {} palabras de su papel (no se muestran).",
        nueva::PALABRAS_A_COMPROBAR
    );
    let n = frase.split_whitespace().count();
    let mut respuestas = Vec::new();
    for pos in nueva::posiciones_al_azar(n)? {
        let r = secreto::pedir_sin_eco(&format!("Palabra n.º {}: ", pos + 1), "una terminal")?;
        respuestas.push((pos, r));
    }
    let refs: Vec<(usize, &str)> = respuestas.iter().map(|(p, r)| (*p, r.as_str())).collect();
    if let Err(n) = nueva::comprobar(&frase, &refs) {
        anyhow::bail!(
            "la palabra n.º {n} no coincide con la frase. Esta frase NO quedó guardada en \
             ningún lado y no debe usarse: destruya lo que anotó y ejecute new-wallet de nuevo"
        );
    }
    eprintln!("Comprobado. Guarde el papel en un lugar seguro: no hay otra copia.");
    Ok(())
}

/// Pide «si» por la entrada estándar.
fn confirmar(e: &Envio) -> anyhow::Result<bool> {
    eprintln!("Resumen del envío:");
    if e.destinos.len() == 1 {
        eprintln!("  destino:  {}", e.destino);
        eprintln!("  monto:    {} QTIC", format_qtic(e.monto));
    } else {
        for (d, m) in &e.destinos {
            eprintln!("  destino:  {} QTIC a {d}", format_qtic(*m));
        }
        eprintln!(
            "  total:    {} QTIC a {} destinos",
            format_qtic(e.monto),
            e.destinos.len()
        );
    }
    eprintln!(
        "  tarifa:   {} QTIC ({} quanta/vB × {} vB)",
        format_qtic(e.tarifa),
        e.tasa,
        e.vsize
    );
    match &e.direccion_cambio {
        Some(d) => eprintln!("  cambio:   {} QTIC a {d}", format_qtic(e.cambio)),
        None => eprintln!("  cambio:   ninguno (lo que sobra va a la tarifa)"),
    }
    eprintln!("  entradas: {}", e.entradas);
    eprint!("¿Enviar? Escriba «si» para confirmar: ");
    let mut l = String::new();
    std::io::stdin().lock().read_line(&mut l)?;
    let r = l.trim().to_lowercase();
    Ok(r == "si" || r == "sí")
}

/// Comando de cartera.
enum Accion {
    Saldo,
    ListarUtxo,
    Historial,
    Enviar {
        destinos: Vec<(String, u64)>,
        tarifa: Option<u64>,
    },
}

async fn cartera_cmd(
    accion: Accion,
    args: CarteraArgs,
    network: Option<String>,
    r: &RpcArgs,
) -> anyhow::Result<()> {
    let net = pick_network(network.as_deref(), None)?;
    let json_out = args.json;
    let rpc = r.abrir(&net)?;
    let mut w = {
        let (frase, contrasena) = args.s.leer()?;
        Cartera::new(net.clone(), &frase, &contrasena, args.cuenta)?
    };
    match accion {
        Accion::Saldo => {
            w.historial(&rpc).await?;
            let s = cartera::saldo(&w.monedas(&rpc).await?);
            if json_out {
                println!(
                    "{}",
                    json!({
                        "confirmado": s.confirmado,
                        "inmaduro": s.inmaduro,
                        "sin_confirmar": s.sin_confirmar as i64,
                    })
                );
            } else {
                println!(
                    "confirmado:    {} QTIC (gastable)",
                    format_qtic(s.confirmado)
                );
                println!(
                    "inmaduro:      {} QTIC (coinbase de menos de {} bloques)",
                    format_qtic(s.inmaduro),
                    net.coinbase_maturity
                );
                println!(
                    "sin confirmar: {} QTIC (neto de la mempool)",
                    format_signed(s.sin_confirmar)
                );
            }
        }
        Accion::ListarUtxo => {
            w.historial(&rpc).await?;
            let ms = w.monedas(&rpc).await?;
            if json_out {
                println!("{}", cartera::listar_monedas_json(&ms));
            } else {
                print!("{}", cartera::listar_monedas(&ms));
            }
        }
        Accion::Historial => {
            let (movs, _) = w.historial(&rpc).await?;
            if json_out {
                let v: Vec<Value> = movs
                    .iter()
                    .map(|m| {
                        json!({
                            "txid": m.txid,
                            "height": m.height,
                            "confirmations": m.confirmations,
                            "coinbase": m.coinbase,
                            "received": m.received,
                            "sent": m.sent,
                        })
                    })
                    .collect();
                println!("{}", Value::Array(v));
            } else {
                for m in &movs {
                    let donde = m
                        .height
                        .map_or("mempool".to_string(), |h| format!("altura {h}"));
                    println!(
                        "{donde:>14}  {}  {} QTIC{}",
                        m.txid,
                        format_signed(m.neto()),
                        if m.coinbase { "  (coinbase)" } else { "" }
                    );
                }
                if movs.is_empty() {
                    println!("(sin movimientos)");
                }
            }
        }
        Accion::Enviar { destinos, tarifa } => {
            let e = w.preparar_envio_varios(&rpc, &destinos, tarifa).await?;
            if !confirmar(&e)? {
                anyhow::bail!("cancelado: no se envió nada");
            }
            let txid = cartera::enviar(&rpc, &e).await?;
            println!("{txid}");
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> anyhow::Result<Vec<Value>> {
        parse_params(&v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
    }

    /// Mismo vector que `quantic-rpc` (calculado aparte con hmac y hashlib de Python).
    #[test]
    fn rpcauth_como_el_nodo() {
        assert_eq!(
            rpcauth_line("u", "sal", "pass"),
            "u:sal$60cca9c2cdeda1106a5238206e3b11bb3bbbd6cf8b4ef377f33a5655d85b238b"
        );
    }

    #[test]
    fn red_por_nombre_o_por_hrp() {
        let n = |net: Option<&str>, hrp: Option<&str>| pick_network(net, hrp).map(|p| p.network);
        assert_eq!(n(None, None).unwrap(), Network::Mainnet);
        assert_eq!(n(Some("testnet"), None).unwrap(), Network::Testnet);
        assert_eq!(n(None, Some("rqt")).unwrap(), Network::Regtest);
        assert_eq!(n(Some("regtest"), Some("rqt")).unwrap(), Network::Regtest);
        let e = n(Some("testnet"), Some("qt")).unwrap_err().to_string();
        assert!(e.contains("--hrp qt") && e.contains("testnet"), "{e}");
        assert!(n(Some("signet"), None).is_err());
        assert!(n(None, Some("bc")).is_err());
    }

    #[test]
    fn cookie_en_la_carpeta_de_la_red() {
        use quantic_cli::rpc::cookie_path;
        use std::path::Path;
        let d = Path::new("/d");
        assert_eq!(
            cookie_path(d, Network::Mainnet),
            PathBuf::from("/d/.cookie")
        );
        assert_eq!(
            cookie_path(d, Network::Testnet),
            PathBuf::from("/d/testnet/.cookie")
        );
        assert_eq!(
            cookie_path(d, Network::Regtest),
            PathBuf::from("/d/regtest/.cookie")
        );
    }

    #[test]
    fn json_si_se_puede_y_si_no_texto() {
        assert_eq!(
            p(&["5", "true", "\"x\"", "[1,2]", "abc", "qt1q…", "1e3"]).unwrap(),
            vec![
                json!(5),
                json!(true),
                json!("x"),
                json!([1, 2]),
                json!("abc"),
                json!("qt1q…"),
                json!(1000.0)
            ]
        );
        // Un id de bloque en hex que empieza con dígitos no se vuelve número.
        let id = "00ab".repeat(24);
        assert_eq!(p(&[&id]).unwrap(), vec![json!(id)]);
        assert!(p(&[]).unwrap().is_empty());
    }

    #[test]
    fn arroba_lee_el_archivo_sin_espacios_a_los_costados() {
        let f = std::env::temp_dir().join(format!("quantic-cli-{}.hex", std::process::id()));
        std::fs::write(&f, "  abcdef\n\n").unwrap();
        let arg = format!("@{}", f.display());
        assert_eq!(p(&[&arg, "1"]).unwrap(), vec![json!("abcdef"), json!(1)]);
        let _ = std::fs::remove_file(&f);
        let e = p(&[&arg]).unwrap_err().to_string();
        assert!(e.contains("no se pudo leer"), "{e}");
    }
}
