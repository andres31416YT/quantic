//! HTML. Todo texto que viene del nodo, de la cadena o del visitante pasa por [`e`] antes de
//! entrar en una página; las páginas no llevan scripts ni recursos de otros sitios.
use quantic_cli::monto::format_qtic;

/// Escapa un texto para ponerlo dentro de un elemento o de un atributo entre comillas.
pub fn e(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// Un monto en QTIC.
pub fn qtic(q: u64) -> String {
    format!("{} QTIC", format_qtic(q))
}

/// Un número con separador de miles (espacio fino), para leer tamaños.
pub fn miles(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            o.push('\u{202f}');
        }
        o.push(c);
    }
    o
}

/// Enlace a un bloque.
pub fn bloque(hash: &str) -> String {
    format!("<a class=\"h\" href=\"/bloque/{0}\">{0}</a>", e(hash))
}

/// Enlace a una transacción; con `en`, el bloque donde está (así se encuentra sin `txindex`).
pub fn tx(txid: &str, en: Option<&str>) -> String {
    match en {
        Some(b) => format!(
            "<a class=\"h\" href=\"/tx/{0}?bloque={1}\">{0}</a>",
            e(txid),
            e(b)
        ),
        None => format!("<a class=\"h\" href=\"/tx/{0}\">{0}</a>", e(txid)),
    }
}

/// Enlace a una dirección.
pub fn direccion(d: &str) -> String {
    format!("<a class=\"h\" href=\"/direccion/{0}\">{0}</a>", e(d))
}

/// Una fila de una tabla de dos columnas. `valor` ya es HTML.
pub fn fila(nombre: &str, valor: &str) -> String {
    format!(
        "<tr><th scope=\"row\">{}</th><td>{valor}</td></tr>\n",
        e(nombre)
    )
}

/// Página completa. `red`: nombre de la red; `aviso`: si las monedas no tienen valor (toda red
/// que no es mainnet). `cuerpo` ya es HTML.
pub fn pagina(red: &str, aviso: bool, titulo: &str, cuerpo: &str) -> String {
    let aviso = if aviso {
        format!(
            "<p class=\"aviso\" role=\"note\"><strong>Red de pruebas ({}).</strong> Sus monedas no \
             tienen valor y la red puede reiniciarse sin conservarlas.</p>\n",
            e(red)
        )
    } else {
        String::new()
    };
    format!(
        "<!DOCTYPE html>\n<html lang=\"es\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{titulo} · Explorador de Quantic ({red})</title>\n\
         <link rel=\"stylesheet\" href=\"/estilo.css\">\n</head>\n<body>\n<header>\n\
         <a class=\"marca\" href=\"/\">Explorador de Quantic</a> <span class=\"red\">{red}</span>\n\
         <a href=\"/l2\">Compromisos L2</a>\n\
         <form action=\"/buscar\" method=\"get\" role=\"search\">\n\
         <label for=\"q\">Buscar</label>\n\
         <input id=\"q\" name=\"q\" maxlength=\"200\" autocomplete=\"off\" spellcheck=\"false\" \
         placeholder=\"Altura, hash de bloque, txid o dirección\">\n\
         <button type=\"submit\">Buscar</button>\n</form>\n</header>\n<main>\n{aviso}\
         <h1>{titulo}</h1>\n{cuerpo}</main>\n<footer>Solo lectura. Los datos vienen de un nodo de \
         {red}; el explorador no guarda nada.</footer>\n</body>\n</html>\n",
        titulo = e(titulo),
        red = e(red),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const MALO: &str = "<script>alert('x')</script>\"><img src=x onerror=alert(1)>&amp;";

    #[test]
    fn escapa_todo_lo_que_cierra_o_abre_html() {
        let s = e(MALO);
        for c in ['<', '>', '"', '\''] {
            assert!(!s.contains(c), "{s}");
        }
        assert_eq!(
            s,
            "&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;&quot;&gt;&lt;img src=x \
             onerror=alert(1)&gt;&amp;amp;"
        );
        assert_eq!(e("abc 123 ñ"), "abc 123 ñ");
    }

    #[test]
    fn la_pagina_no_deja_pasar_texto_sin_escapar() {
        let p = pagina(MALO, true, MALO, "");
        assert!(!p.contains("<script>"), "{p}");
        assert!(!p.contains("<img"), "{p}");
        assert!(p.contains("&lt;script&gt;"));
        for t in [
            bloque(MALO),
            tx(MALO, Some(MALO)),
            tx(MALO, None),
            direccion(MALO),
            fila(MALO, ""),
        ] {
            assert!(!t.contains("<script>") && !t.contains("\"><img"), "{t}");
        }
        // Sin scripts ni recursos de otros sitios.
        let p = pagina("regtest", true, "Inicio", "");
        assert!(!p.contains("<script") && !p.contains("http://") && !p.contains("https://"));
    }

    #[test]
    fn el_aviso_sale_fuera_de_mainnet() {
        assert!(pagina("regtest", true, "x", "").contains("no tienen valor"));
        assert!(!pagina("mainnet", false, "x", "").contains("no tienen valor"));
    }

    #[test]
    fn numeros_legibles() {
        assert_eq!(miles(0), "0");
        assert_eq!(miles(999), "999");
        assert_eq!(miles(1_000), "1\u{202f}000");
        assert_eq!(miles(4_627_000), "4\u{202f}627\u{202f}000");
        assert_eq!(
            qtic(150_000_000),
            format!("{} QTIC", format_qtic(150_000_000))
        );
    }
}
