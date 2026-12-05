# Cómo contribuir

1. Abra un issue antes de cambios grandes. Cambios de consenso necesitan una QIP en `docs/qip/`.
2. Rama desde `main`, commits pequeños, mensajes en imperativo.
3. Antes de abrir el PR: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace`, `cargo deny check`.
4. Código de consenso (`quantic-consensus`, `quantic-script`, `quantic-crypto`): dos revisiones
   aprobadas de `CODEOWNERS`, pruebas nuevas y, si cambia un formato, vectores en `spec/vectors/`.
5. Prohibido: `unsafe`, `unwrap()` fuera de pruebas, aritmética de montos sin comprobar,
   dependencias nuevas sin justificar en el PR.
