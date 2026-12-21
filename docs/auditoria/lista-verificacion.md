# Lista de verificación

Una fila por regla de [`consensus-rules.md`](../consensus-rules.md) y por propiedad de
[`audit-scope.md`](../audit-scope.md) § 2.2: dónde está, qué la prueba y qué le falta. Hecha el
21-dic-2026 sobre el commit `f981087` y puesta al día con las pruebas de los 16 huecos altos.
`scripts/verificar-alcance-auditoria.py` comprueba en el CI que los archivos, pruebas y funciones
citados existen; que una prueba demuestre lo que dice la fila, no.

## Cómo se decidió el estado

Se rompió a propósito cada condición, de una en una, en copias aparte del código (113 cambios), y
se corrieron las pruebas. El estado sale de ahí, no de leer los nombres de las pruebas.

- **cubierta:** se rompió cada condición que lista la nota y siempre falló alguna prueba.
- **parcial:** alguna condición se puede romper sin que falle ninguna prueba, o la propiedad no se
  puede demostrar con pruebas. La nota dice cuál.
- **sin prueba:** ninguna prueba falla, se rompa lo que se rompa.

**`parcial` no quiere decir que la regla esté mal en el código.** Quiere decir que, si un cambio futuro
la rompe, el CI no avisa.

| Estado | Reglas C1–C24 | Propiedades § 2.2 |
|---|---|---|
| cubierta | 18 | 1 |
| parcial | 6 | 7 |
| sin prueba | 0 | 0 |

Al romper las condiciones por primera vez, 31 no hacían fallar ninguna prueba: son los 26 huecos de
[Huecos antes de la auditoría](#huecos-antes-de-la-auditoría). Los 16 de prioridad alta ya tienen
prueba; quedan 10 de prioridad media.

**Hay un aviso de seguridad privado sin publicar** ([autorrevisión](autorrevision.md) § 1). El estado
de cada fila habla de las pruebas de esa condición, no de ese hallazgo; se revisará al publicarlo.

**Límites del método.** Una condición `cubierta` está probada frente al cambio que se le hizo, no
frente a cualquiera. Las que pasaron la primera tanda (crates en alcance y `quantic-testkit`) se
volvieron a probar con todo el workspace y `reorg_red`, agrupadas en tres lotes: en teoría, un cambio
podría tapar a otro del mismo lote. No se corrieron los fuzzers ni `carga_red` contra cada cambio.

## Reglas de consenso

| Regla | Archivo y función | Prueba o vector | Fuzzer | Estado | Nota |
|---|---|---|---|---|---|
| **C1** Codificación canónica | `crates/quantic-primitives/src/encode.rs` | `crates/quantic-primitives/src/encode.rs::varint_rejects_non_canonical`, `crates/quantic-testkit/tests/vectores.rs::vectores_de_extensiones`, `crates/quantic-script/src/tests.rs::diecisiete_elementos_no_decodifican_ni_verifican`, `crates/quantic-primitives/src/encode.rs::varint_de_5_y_9_bytes_solo_minimo`, `crates/quantic-testkit/tests/huecos_consenso.rs::h13_el_marcador_de_auxpow_es_0_o_1`, `crates/quantic-primitives/src/encode.rs::monto_por_encima_del_tope_no_decodifica`, `crates/quantic-testkit/tests/huecos_consenso.rs::h14_las_salidas_de_una_tx_no_suman_mas_del_tope` | `fuzz/fuzz_targets/decode_block.rs`, `fuzz/fuzz_targets/decode_tx.rs` | `parcial` | CompactSize de todos los largos, bytes sobrantes, montos, marcador de AuxPoW y número de testigos, probados. Falta H22. Los fuzzers comprueban la ida y vuelta, pero corren de noche, no en cada PR |
| **C2** txid y wtxid | `crates/quantic-crypto/src/ids.rs::txid`, `crates/quantic-crypto/src/ids.rs::wtxid` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_genesis`, `crates/quantic-testkit/tests/vectores.rs::vectores_de_extensiones` | ninguno | `cubierta` | Vectores con generador independiente |
| **C3** Merkle sin duplicar el último nodo | `crates/quantic-crypto/src/hash.rs::merkle_root`, `crates/quantic-consensus/src/validation.rs::check_block` | `crates/quantic-crypto/src/hash.rs::merkle_sin_duplicado`, `crates/quantic-chainstate/src/chain.rs::huerfano_y_cuerpo_alterado`, `crates/quantic-testkit/tests/huecos_consenso.rs::h8_un_testigo_alterado_no_coincide_con_la_raiz` | ninguno | `cubierta` | El árbol y las dos raíces |
| **C4** Dificultad ASERT en dos fases | `crates/quantic-consensus/src/pow.rs::next_bits`, `crates/quantic-chainstate/src/chain.rs::asert_anchor` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_asert`, `crates/quantic-consensus/src/pow.rs::transicion_sin_salto`, `crates/quantic-node/src/presync.rs::presync_y_cadena_dan_la_misma_dificultad`, `crates/quantic-chainstate/src/chain.rs::encabezado_del_futuro_o_con_bits_malos` | ninguno | `cubierta` | Se rompieron el polinomio, la vida media, la transición, el ancla (en `pow.rs` y en `chain.rs`) y la exigencia de los `bits` |
| **C5** Prueba de trabajo directa o AuxPoW | `crates/quantic-consensus/src/validation.rs::check_header`, `crates/quantic-consensus/src/auxpow.rs::check_auxpow` | `crates/quantic-consensus/src/auxpow.rs::acepta_prueba_valida`, `crates/quantic-testkit/tests/mineria_fusionada.rs::pruebas_malas_se_rechazan_sin_tocar_la_cadena`, `crates/quantic-testkit/tests/huecos_consenso.rs::h6_un_encabezado_sin_trabajo_no_vale`, `crates/quantic-testkit/tests/huecos_consenso.rs::h7_check_header_comprueba_la_auxpow` | `fuzz/fuzz_targets/auxpow.rs` | `cubierta` | El trabajo propio y el del bloque padre, en `check_auxpow` y en `check_header` |
| **C6** Etiqueta e id una sola vez en la coinbase de BTC | `crates/quantic-consensus/src/auxpow.rs::check_auxpow`, `crates/quantic-consensus/src/auxpow.rs::count_occurrences` | `crates/quantic-consensus/src/auxpow.rs::rechaza_compromiso_duplicado`, `crates/quantic-testkit/tests/mineria_fusionada.rs::pruebas_malas_se_rechazan_sin_tocar_la_cadena`, `crates/quantic-testkit/tests/huecos_consenso.rs::h7_check_header_comprueba_la_auxpow` | `fuzz/fuzz_targets/auxpow.rs` | `cubierta` | Unicidad, id, rama y orden de la rama, en la función y al validar el encabezado |
| **C7** Hora: mediana de 11 y hora futura | `crates/quantic-consensus/src/validation.rs::max_future_secs`, `crates/quantic-consensus/src/validation.rs::check_header` | `crates/quantic-chainstate/src/chain.rs::hora_no_posterior_a_la_mtp_es_invalida`, `crates/quantic-testkit/tests/hora_futura_arranque.rs::validacion_y_presync_coinciden_en_el_limite`, `crates/quantic-testkit/tests/bloqueos_tiempo.rs::absoluto_por_tiempo_usa_el_mtp_y_no_la_hora_del_bloque` | ninguno | `cubierta` | Fronteras exactas de la mediana y del límite en las dos fases |
| **C8** Límite adaptativo y penalización | `crates/quantic-consensus/src/blocksize.rs::limits`, `crates/quantic-consensus/src/blocksize.rs::penalized_subsidy`, `crates/quantic-consensus/src/validation.rs::connect_block` | `crates/quantic-consensus/src/blocksize.rs::limites_en_rango`, `crates/quantic-consensus/src/blocksize.rs::penalizacion_cuadratica`, `crates/quantic-testkit/tests/peor_bloque.rs::la_hoja_0x03_no_mete_mas_firmas_que_la_0x01`, `crates/quantic-testkit/tests/tarifa_base.rs::bloques_llenos_suben_la_base_y_vacios_la_bajan_al_minimo`, `crates/quantic-testkit/tests/huecos_consenso.rs::h5_el_subsidio_se_cobra_con_la_penalizacion_descontada` | ninguno | `cubierta` | Límite, fórmula, ventana y cobro del subsidio al conectar |
| **C9** Coinbase: primera, única, altura, madurez | `crates/quantic-consensus/src/validation.rs::check_block`, `crates/quantic-consensus/src/validation.rs::connect_block` | `crates/quantic-chainstate/src/chain.rs::bloque_invalido_marca_a_sus_hijos`, `crates/quantic-testkit/tests/huecos_consenso.rs::h3_la_coinbase_madura_a_los_100_bloques`, `crates/quantic-testkit/tests/huecos_consenso.rs::h4_la_coinbase_es_la_primera_la_unica_y_lleva_la_altura` | ninguno | `cubierta` | Primera, única, altura, madurez (99 y 100 bloques) y cobro máximo |
| **C10** Tarifa base y quema por bloque | `crates/quantic-consensus/src/fees.rs::next_base_fee`, `crates/quantic-consensus/src/fees.rs::split_block_fees`, `crates/quantic-consensus/src/validation.rs::connect_block` | `crates/quantic-consensus/src/fees.rs::quema_por_bloque`, `crates/quantic-testkit/tests/vectores.rs::vectores_de_quema_por_bloque`, `crates/quantic-testkit/tests/vectores.rs::vectores_de_tarifa_base`, `crates/quantic-testkit/tests/tarifa_base.rs::pagar_un_quanta_menos_que_la_base_se_rechaza`, `crates/quantic-testkit/tests/huecos_consenso.rs::h2_ninguna_tx_paga_mas_de_lo_que_gasta`, `crates/quantic-testkit/tests/huecos_consenso.rs::h11_el_objetivo_de_la_base_sale_del_limite_duro` | ninguno | `cubierta` | La quema, la evolución de la base, su objetivo y la tarifa negativa |
| **C11** Hoja 0x01: Schnorr **y** ML-DSA-87 | `crates/quantic-crypto/src/hybrid.rs::verify`, `crates/quantic-script/src/verify.rs::verify_input` | `crates/quantic-crypto/src/hybrid.rs::ambas_firmas_obligatorias`, `crates/quantic-crypto/src/hybrid.rs::no_separable_schnorr_cambiada`, `crates/quantic-testkit/tests/vectores.rs::vectores_de_sighash_con_extensiones`, `crates/quantic-testkit/tests/gasto_hibrido.rs::gasto_hibrido_de_punta_a_punta`, `crates/quantic-crypto/src/hybrid.rs::mldsa_valida_sobre_una_schnorr_invalida_no_vale` | `fuzz/fuzz_targets/verify_input.rs`, `fuzz/fuzz_targets/mldsa_differential.rs` | `cubierta` | Cada mitad por separado, el combinador y la verificación al conectar |
| **C12** Hoja 0x02 solo con la válvula | `crates/quantic-script/src/verify.rs::verify_input`, `crates/quantic-consensus/src/validation.rs::connect_block` | `crates/quantic-script/src/tests.rs::hoja_de_recuperacion_solo_con_la_valvula`, `crates/quantic-testkit/tests/huecos_consenso.rs::h10_la_hoja_de_recuperacion_no_vale_en_un_bloque_con_la_valvula_apagada` | `fuzz/fuzz_targets/verify_input.rs` | `cubierta` | En `verify_input` y al conectar un bloque |
| **C13** Commit-reveal con la válvula activa | `crates/quantic-consensus/src/commit_reveal.rs::check`, `crates/quantic-consensus/src/validation.rs::connect_block`, `crates/quantic-chainstate/src/lib.rs::apply_block`, `crates/quantic-chainstate/src/lib.rs::undo_block` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_commit_reveal`, `crates/quantic-consensus/src/commit_reveal.rs::gana_el_commit_mas_antiguo`, `crates/quantic-testkit/tests/commit_reveal.rs::solo_vale_el_commit_mas_antiguo_aunque_el_otro_sea_profundo`, `crates/quantic-testkit/tests/commit_reveal.rs::cada_commit_sirve_para_un_solo_gasto` | `fuzz/fuzz_targets/decode_commit.rs` | `parcial` | `C`, espera, antigüedad, hojas afectadas y salida fuera del UTXO, probados. Faltan H17, H18 y H19 |
| **C14** Versiones de hoja y forma del testigo | `crates/quantic-script/src/leaf.rs::decode`, `crates/quantic-script/src/verify.rs::verify_input` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_versiones_de_hoja`, `crates/quantic-script/src/tests.rs::hojas_conocidas_siguen_exigiendo_exactamente_3_elementos`, `crates/quantic-script/src/tests.rs::hoja_o_prueba_que_no_es_del_compromiso`, `crates/quantic-script/src/tests.rs::prueba_de_mas_de_8_niveles_no_vale`, `crates/quantic-testkit/tests/versiones_de_hoja.rs::hoja_desconocida_con_cualquier_forma_vale_en_un_bloque` | `fuzz/fuzz_targets/verify_input.rs` | `cubierta` | Forma exacta, compromiso, profundidad y versión desconocida en un bloque |
| **C15** Checkpoint 5 de 7 con dos firmas | `crates/quantic-consensus/src/checkpoint.rs::verify`, `crates/quantic-chainstate/src/chain.rs::conflicts_checkpoint` | `crates/quantic-ckp/src/lib.rs::cinco_de_siete_valen_cuatro_no_y_otra_red_tampoco`, `crates/quantic-chainstate/src/chain.rs::checkpoint_rechaza_ramas_que_lo_contradicen`, `crates/quantic-testkit/tests/checkpoints.rs::checkpoint_falsificado_castiga_y_no_se_guarda`, `crates/quantic-ckp/src/lib.rs::cinco_firmas_con_una_mitad_mala_no_alcanzan` | ninguno | `parcial` | La red en el mensaje y el rechazo de ramas, el umbral con firmas malas y las dos firmas de cada custodio, probados. Falta H20. `is_active` y `contradicts_checkpoint` no los llama nadie |
| **C16** Reorganización ≤ 20 y rama oculta | `crates/quantic-consensus/src/reorg.rs::choose`, `crates/quantic-chainstate/src/chain.rs::activate_best_chain` | `crates/quantic-consensus/src/reorg.rs::rama_oculta_necesita_doble_trabajo`, `crates/quantic-node/tests/reorg_red.rs::reorg_de_max_reorg_depth_se_acepta`, `crates/quantic-node/tests/reorg_red.rs::un_bloque_mas_que_el_limite_activa_modo_seguro_y_alerta` | ninguno | `parcial` | La frontera de 20 y 21 y el trabajo doble, probados. Falta H21 |
| **C17** Emisión | `crates/quantic-consensus/src/emission.rs::subsidy` | `crates/quantic-consensus/src/emission.rs::llega_a_la_cola`, `crates/quantic-consensus/src/emission.rs::cola_desde_quinta_reduccion`, `crates/quantic-consensus/tests/parametros_congelados.rs::constantes_de_consenso` | ninguno | `cubierta` | Intervalo y cola |
| **C18** Génesis | `crates/quantic-consensus/src/genesis.rs` | `crates/quantic-consensus/src/genesis.rs::solo_regtest_tiene_genesis`, `crates/quantic-testkit/tests/vectores.rs::vectores_de_genesis` | ninguno | `parcial` | Los de mainnet y testnet no existen (S4). Faltan H23 y H24 |
| **C19** Invalidez permanente | `crates/quantic-chainstate/src/chain.rs::mark_failed`, `crates/quantic-chainstate/src/chain.rs::accept_block` | `crates/quantic-chainstate/src/chain.rs::bloque_invalido_marca_a_sus_hijos`, `crates/quantic-chainstate/src/chain.rs::huerfano_y_cuerpo_alterado` | ninguno | `parcial` | Los descendientes y el fallo al conectar, probados. Falta H25. Si no se marca a los hijos, la prueba no falla: se cuelga |
| **C20** Bloqueo absoluto | `crates/quantic-consensus/src/timelock.rs::is_final`, `crates/quantic-consensus/src/validation.rs::check_block` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_bloqueos_por_tiempo`, `crates/quantic-testkit/tests/bloqueos_tiempo.rs::absoluto_por_altura_frontera_en_bloque_y_mempool`, `crates/quantic-testkit/tests/bloqueos_tiempo.rs::coinbase_exenta_aunque_su_secuencia_no_sea_final` | ninguno | `cubierta` | Vectores con generador independiente |
| **C21** Bloqueo relativo | `crates/quantic-consensus/src/timelock.rs::sequence_locks_ok`, `crates/quantic-chainstate/src/index.rs::median_time_past` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_bloqueos_por_tiempo`, `crates/quantic-testkit/tests/bloqueos_tiempo.rs::relativo_por_tiempo_frontera_de_1_s_y_de_512_s`, `crates/quantic-testkit/tests/bloqueos_tiempo.rs::relativo_moneda_del_mismo_bloque` | ninguno | `cubierta` | Vectores con generador independiente |
| **C22** Hoja de política 0x03 | `crates/quantic-script/src/leaf.rs::decode`, `crates/quantic-script/src/verify.rs::verify_policy` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_la_hoja_de_politica`, `crates/quantic-script/src/tests_policy.rs::una_llave_equivocada_invalida`, `crates/quantic-script/src/tests_policy.rs::codificaciones_invalidas`, `crates/quantic-script/src/tests_policy.rs::todas_las_condiciones_a_la_vez`, `crates/quantic-script/src/tests_policy.rs::selector_con_bits_de_mas_o_de_menos` | `fuzz/fuzz_targets/decode_policy_leaf.rs`, `fuzz/fuzz_targets/verify_input.rs` | `cubierta` | Llaves, llaves repetidas, preimagen, `after`, `older`, selector y número de firmas |
| **C23** Costo por firma | `crates/quantic-consensus/src/blocksize.rs::block_cost_with_len`, `crates/quantic-script/src/leaf.rs::mldsa_sig_count` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_costo_por_firma`, `crates/quantic-testkit/tests/peor_bloque.rs::la_hoja_0x03_no_mete_mas_firmas_que_la_0x01` | `fuzz/fuzz_targets/decode_policy_leaf.rs` | `cubierta` | `sig_cost.json` está escrito a mano en Python: no lo reproduce ningún generador |
| **C24** Extensiones de transacción | `crates/quantic-primitives/src/tx.rs::extensions_well_formed`, `crates/quantic-script/src/sighash.rs::sighash`, `crates/quantic-consensus/src/validation.rs::check_tx_basic` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_extensiones`, `crates/quantic-primitives/src/tx.rs::topes_de_extensiones`, `crates/quantic-script/src/tests.rs::sighash_v2_cubre_las_extensiones`, `crates/quantic-testkit/tests/extensiones.rs::extensiones_fuera_de_tope_invalidan_el_bloque` | `fuzz/fuzz_targets/decode_tx.rs` | `cubierta` | Topes, orden y firma, al decodificar y al validar |

## Propiedades de § 2.2

| Propiedad | Archivo y función | Prueba o vector | Fuzzer | Estado | Nota |
|---|---|---|---|---|---|
| **1** Ninguna firma falsificable con un solo esquema roto | `crates/quantic-crypto/src/hybrid.rs::verify`, `crates/quantic-crypto/src/mldsa.rs::verify` | `crates/quantic-crypto/src/hybrid.rs::ambas_firmas_obligatorias`, `crates/quantic-crypto/src/kat.rs::mldsa87_las_dos_implementaciones_coinciden`, `crates/quantic-crypto/src/hybrid.rs::mldsa_valida_sobre_una_schnorr_invalida_no_vale` | `fuzz/fuzz_targets/mldsa_differential.rs`, `fuzz/fuzz_targets/verify_input.rs` | `parcial` | Falta H26. La no separabilidad es un argumento criptográfico: las pruebas no la demuestran |
| **2** Separación de dominios | `crates/quantic-crypto/src/hash.rs::tagged`, `crates/quantic-script/src/sighash.rs::sighash` | `crates/quantic-crypto/src/hash.rs::tags_tienen_formato_y_no_se_repiten`, `crates/quantic-testkit/tests/extensiones.rs::una_firma_v1_no_vale_como_v2_ni_al_reves`, `crates/quantic-script/src/tests_policy.rs::firma_de_otra_hoja_no_sirve` | ninguno | `parcial` | Etiquetas y sighash, probados. No hay una prueba que cruce los contextos de firma de todos los usos entre sí |
| **3** Codificación canónica | `crates/quantic-primitives/src/encode.rs` | `crates/quantic-primitives/src/encode.rs::varint_rejects_non_canonical`, `crates/quantic-primitives/src/tx.rs::ida_y_vuelta_aleatoria`, `crates/quantic-primitives/src/tx.rs::decodificar_no_reserva_de_mas` | `fuzz/fuzz_targets/decode_tx.rs`, `fuzz/fuzz_targets/decode_block.rs`, `fuzz/fuzz_targets/decode_commit.rs`, `fuzz/fuzz_targets/decode_policy_leaf.rs` | `parcial` | Lo mismo que C1 |
| **4** Conservación de valor | `crates/quantic-consensus/src/validation.rs::connect_block`, `crates/quantic-chainstate/src/lib.rs::apply_block`, `crates/quantic-chainstate/src/lib.rs::undo_block` | `crates/quantic-chainstate/tests/utxo_propiedad.rs::utxo_igual_al_recalculado`, `crates/quantic-testkit/tests/utxo_mismo_bloque.rs::salida_gastada_en_su_mismo_bloque_no_se_gasta_dos_veces`, `crates/quantic-testkit/tests/quema_por_bloque.rs::reorganizacion_que_separa_padre_e_hijo`, `crates/quantic-mempool/src/tests.rs::entradas_repetidas_son_invalidas_por_consenso`, `crates/quantic-testkit/tests/huecos_consenso.rs::h1_dos_tx_del_bloque_no_gastan_la_misma_moneda`, `crates/quantic-testkit/tests/huecos_consenso.rs::h2_ninguna_tx_paga_mas_de_lo_que_gasta`, `crates/quantic-testkit/tests/huecos_consenso.rs::h3_la_coinbase_madura_a_los_100_bloques`, `crates/quantic-testkit/tests/huecos_consenso.rs::h4_la_coinbase_es_la_primera_la_unica_y_lleva_la_altura`, `crates/quantic-testkit/tests/huecos_consenso.rs::h5_el_subsidio_se_cobra_con_la_penalizacion_descontada`, `crates/quantic-primitives/src/encode.rs::monto_por_encima_del_tope_no_decodifica`, `crates/quantic-testkit/tests/huecos_consenso.rs::h14_las_salidas_de_una_tx_no_suman_mas_del_tope` | ninguno | `parcial` | Aplicar y deshacer, la quema, el doble gasto, la tarifa negativa, la madurez, el subsidio y los topes, probados. Falta H24 |
| **5** Costo de validación acotado | `crates/quantic-consensus/src/blocksize.rs::block_cost_with_len`, `crates/quantic-script/src/verify.rs::verify_policy` | `crates/quantic-testkit/tests/peor_bloque.rs::ningun_k_le_gana_a_la_0x01`, `crates/quantic-script/src/tests_policy.rs::orden_barato_primero` | `fuzz/fuzz_targets/decode_block.rs`, `fuzz/fuzz_targets/decode_message.rs` | `parcial` | El número de firmas, probado. Faltan los topes de H22. El tiempo se mide en `docs/benchmarks.md`; ninguna prueba lo limita |
| **6** Determinismo | `crates/quantic-consensus/src/validation.rs::connect_block`, `crates/quantic-chainstate/src/chain.rs::derive` | `crates/quantic-testkit/tests/vectores.rs::vectores_de_asert`, `crates/quantic-chainstate/tests/indices_propiedad.rs`, `crates/quantic-chainstate/src/chain.rs::reconstruir_da_lo_mismo`, `crates/quantic-testkit/tests/huecos_consenso.rs::h8_un_testigo_alterado_no_coincide_con_la_raiz`, `crates/quantic-testkit/tests/huecos_consenso.rs::h11_el_objetivo_de_la_base_sale_del_limite_duro`, `crates/quantic-primitives/src/encode.rs::varint_de_5_y_9_bytes_solo_minimo`, `crates/quantic-testkit/tests/huecos_consenso.rs::h13_el_marcador_de_auxpow_es_0_o_1` | `fuzz/fuzz_targets/mldsa_differential.rs` | `parcial` | El CI corre las pruebas en Linux, Windows y macOS, pero ninguna compara dos nodos con la misma punta |
| **7** Compatibilidad hacia adelante | `crates/quantic-script/src/verify.rs::verify_input`, `crates/quantic-primitives/src/tx.rs::extensions_well_formed` | `crates/quantic-testkit/tests/versiones_de_hoja.rs::hoja_desconocida_con_cualquier_forma_vale_en_un_bloque`, `crates/quantic-script/src/tests.rs::hoja_desconocida_vale_en_consenso_y_no_en_politica`, `crates/quantic-testkit/tests/extensiones.rs::extension_desconocida_valida_en_consenso_pero_no_estandar`, `crates/quantic-primitives/src/tx.rs::las_extensiones_pesan_completas` | `fuzz/fuzz_targets/verify_input.rs` | `cubierta` | Hojas y extensiones, en consenso y en política |
| **8** Commit-reveal | `crates/quantic-consensus/src/commit_reveal.rs::check`, `crates/quantic-chainstate/src/lib.rs::apply_block` | `crates/quantic-testkit/tests/commit_reveal.rs::solo_vale_el_commit_mas_antiguo_aunque_el_otro_sea_profundo`, `crates/quantic-testkit/tests/commit_reveal.rs::reorganizacion_que_quita_el_commit_honesto_promueve_el_siguiente`, `crates/quantic-testkit/tests/commit_reveal.rs::la_hoja_de_politica_tambien_exige_commit` | `fuzz/fuzz_targets/decode_commit.rs` | `parcial` | Faltan H17, H18 y H19 |

## Huecos antes de la auditoría

Condiciones que el código comprueba y que ninguna prueba vigilaba. Prioridad **alta** si afecta a la
conservación de valor, las firmas o el determinismo; dentro de cada prioridad, de más a menos urgente.

Excepción al criterio: las de C13 van como **media** porque la válvula está apagada en todas las redes
(`emergency_from_height` es `None`). Pasan a alta antes de poder encenderla.

### Abiertos

| Hueco | Prioridad | Regla | Lo que falta probar |
|---|---|---|---|
| H17 | media | C13 | Dos tx del mismo bloque que usan el mismo commit |
| H18 | media | C13 | Más de 8 commits pendientes para la misma clave |
| H19 | media | C13 | Que deshacer un bloque devuelva el commit consumido al principio de la lista y no al final |
| H20 | media | C15 | Un checkpoint que caduca a los 262 800 bloques |
| H21 | media | C16 | La frontera del margen de tiempo a partir del cual una rama cuenta como oculta |
| H22 | media | C1, prop. 5 | Un elemento de testigo por encima de `MAX_WITNESS_ITEM_BYTES` y una rama de AuxPoW de más de 32 niveles |
| H23 | media | C18 | Un génesis cuyo id no es el fijado para la red |
| H24 | media | C18 | Que la coinbase del génesis no esté en el UTXO |
| H25 | media | C19 | Que un bloque rechazado por `check_block` quede marcado (solo se prueba el fallo al conectar) |
| H26 | media | Prop. 1 | Con `dual-verify`, que baste con que una de las dos librerías rechace. Hace falta una firma en la que no coincidan, o un doble de prueba |

### Cerrados

Los 16 de prioridad alta. Al volver a quitar cada condición, falla la prueba indicada y ninguna otra de
las nuevas.

| Hueco | Regla | Qué se prueba | Prueba |
|---|---|---|---|
| H1 | Prop. 4 | Dos tx del mismo bloque que gastan la misma moneda del UTXO (`MissingInput`) | `crates/quantic-testkit/tests/huecos_consenso.rs::h1_dos_tx_del_bloque_no_gastan_la_misma_moneda` |
| H2 | C10, prop. 4 | Una tx con salidas mayores que sus entradas, en un bloque cuyo total sí cubre la base | `crates/quantic-testkit/tests/huecos_consenso.rs::h2_ninguna_tx_paga_mas_de_lo_que_gasta` |
| H3 | C9 | Gastar una coinbase con 99 confirmaciones, y con 100 | `crates/quantic-testkit/tests/huecos_consenso.rs::h3_la_coinbase_madura_a_los_100_bloques` |
| H4 | C9 | Primera tx que no es coinbase; dos coinbase; coinbase con otra altura en `lock_time` | `crates/quantic-testkit/tests/huecos_consenso.rs::h4_la_coinbase_es_la_primera_la_unica_y_lleva_la_altura` |
| H5 | C8 | Un bloque por encima de la zona libre que cobra el subsidio sin restar la penalización | `crates/quantic-testkit/tests/huecos_consenso.rs::h5_el_subsidio_se_cobra_con_la_penalizacion_descontada` |
| H6 | C5 | Un encabezado sin AuxPoW cuyo hash no llega al objetivo (`BadPow`) | `crates/quantic-testkit/tests/huecos_consenso.rs::h6_un_encabezado_sin_trabajo_no_vale` |
| H7 | C5, C6 | Un encabezado con una AuxPoW inválida, por `check_header` y no solo por `submitauxblock` | `crates/quantic-testkit/tests/huecos_consenso.rs::h7_check_header_comprueba_la_auxpow` |
| H8 | C3 | Un testigo alterado con los txid intactos (`witness_root` no coincide) | `crates/quantic-testkit/tests/huecos_consenso.rs::h8_un_testigo_alterado_no_coincide_con_la_raiz` |
| H9 | C11, prop. 1 | Una firma Schnorr inválida con una ML-DSA válida que la cubre: es la mitad del «Y» | `crates/quantic-crypto/src/hybrid.rs::mldsa_valida_sobre_una_schnorr_invalida_no_vale` |
| H10 | C12 | Un bloque que gasta una hoja 0x02 con la válvula apagada | `crates/quantic-testkit/tests/huecos_consenso.rs::h10_la_hoja_de_recuperacion_no_vale_en_un_bloque_con_la_valvula_apagada` |
| H11 | C10 | Que el objetivo de la base use el límite duro y no la zona libre, cuando son distintos | `crates/quantic-testkit/tests/huecos_consenso.rs::h11_el_objetivo_de_la_base_sale_del_limite_duro` |
| H12 | C1 | CompactSize no mínimo de 5 y de 9 bytes | `crates/quantic-primitives/src/encode.rs::varint_de_5_y_9_bytes_solo_minimo` |
| H13 | C1 | Marcador de AuxPoW distinto de 0 y 1 | `crates/quantic-testkit/tests/huecos_consenso.rs::h13_el_marcador_de_auxpow_es_0_o_1` |
| H14 | C1, prop. 4 | Montos por encima de `MAX_MONEY`, al decodificar y al sumar | `crates/quantic-primitives/src/encode.rs::monto_por_encima_del_tope_no_decodifica`, `crates/quantic-testkit/tests/huecos_consenso.rs::h14_las_salidas_de_una_tx_no_suman_mas_del_tope` |
| H15 | C15 | Cinco firmas de las que solo cuatro son válidas | `crates/quantic-ckp/src/lib.rs::cinco_firmas_con_una_mitad_mala_no_alcanzan` |
| H16 | C15 | Un custodio con una firma válida y la otra no (ML-DSA o SLH-DSA) | `crates/quantic-ckp/src/lib.rs::cinco_firmas_con_una_mitad_mala_no_alcanzan` |

### Comprobaciones repetidas (no son huecos)

Quitar estas cuatro tampoco hace fallar ninguna prueba, pero porque otra comprobación rechaza lo mismo:

- Bits del selector 0x03 por encima de `n`: la llave que piden no existe y la firma no pasa.
- Dos tx idénticas en un bloque: gastan las mismas monedas (es H1 lo que hay que probar).
- Al deshacer, saltarse las monedas creadas en el mismo bloque: `apply_block` ya no las guarda. Solo
  sirve para datos de deshacer antiguos.
- Volver a codificar la llave ML-DSA para compararla: con el largo fijo, cada llave tiene una sola
  codificación.
