//! Etiquetas de dominio: todas `QTC-<NOMBRE>-v1`, registradas en
//! `quantic_crypto::hash::tags::ALL`, sin repetirse, y con su fila en `docs/consensus-rules.md`.
//! Falla si el código usa una etiqueta fuera del registro o con otro formato (por ejemplo, un
//! `Quantic/...` viejo). `QNTCBLK:` (marcador AuxPoW, S3) no es una etiqueta de hash.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use quantic_crypto::hash::tags;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Palabras `QTC-…` (letras, números y guiones) y `Quantic/…` que aparecen en el texto.
fn tokens(s: &str) -> Vec<String> {
    let mut v = Vec::new();
    for prefix in ["QTC-", "Quantic/"] {
        let mut from = 0;
        while let Some(i) = s[from..].find(prefix) {
            let start = from + i;
            let end = s[start + prefix.len()..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .map_or(s.len(), |j| start + prefix.len() + j);
            // El prefijo solo (para describir el formato) no es una etiqueta.
            if end > start + prefix.len() {
                v.push(s[start..end].to_string());
            }
            from = end;
        }
    }
    v
}

#[test]
fn todas_las_etiquetas_del_codigo_estan_registradas_y_bien_formadas() {
    let registry: HashSet<&str> = tags::ALL.iter().copied().collect();
    assert_eq!(
        registry.len(),
        tags::ALL.len(),
        "etiqueta repetida en el registro"
    );
    let mut files = Vec::new();
    for d in ["crates", "fuzz/fuzz_targets"] {
        rust_files(&root().join(d), &mut files);
    }
    assert!(files.len() > 50);
    let mut bad: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in &files {
        if f.ends_with("tests/etiquetas.rs") {
            continue;
        }
        let s = fs::read_to_string(f).unwrap();
        for t in tokens(&s) {
            if !registry.contains(t.as_str()) {
                bad.entry(t).or_default().push(f.display().to_string());
            }
        }
    }
    assert!(
        bad.is_empty(),
        "etiquetas fuera del registro o mal formadas: {bad:#?}"
    );
}

#[test]
fn la_tabla_de_consensus_rules_esta_completa() {
    let doc = fs::read_to_string(root().join("docs/consensus-rules.md")).unwrap();
    let start = doc
        .find("## Etiquetas de dominio")
        .expect("falta la sección");
    let section = &doc[start..];
    let section = &section[..section[3..].find("\n## ").map_or(section.len(), |i| i + 3)];
    let in_table: Vec<String> = tokens(section)
        .into_iter()
        .filter(|t| t.starts_with("QTC-") && t.ends_with("-v1"))
        .collect();
    for t in tags::ALL {
        assert_eq!(
            in_table.iter().filter(|x| x == t).count(),
            1,
            "{t}: tiene que estar exactamente una vez en la tabla"
        );
    }
    for t in &in_table {
        assert!(
            tags::ALL.contains(&t.as_str()),
            "{t} está en la tabla pero no en el código"
        );
    }
}
