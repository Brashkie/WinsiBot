//! nlp.rs — Fast rule-based NLP pre-processor
//!
//! Detecta intenciones obvias (spam, saludo, comando, insulto, nsfw) en Rust
//! antes de enviar a Python. Sub-milisegundo, sin ML.
//!
//! TypeScript llama POST /nlp/fast → si intent != "unknown" lo usa directamente,
//! si intent == "unknown" delega a Python /api/v1/intent/classify.

use crate::http::server::{extract::State, http::StatusCode, response::Json};
use crate::util::clock::Utc;
use serde::Deserialize;

use crate::routes::AppState;

// ── Detección de flood de caracteres repetidos — sin regex ────────────────────
// Antes era Regex::new(r"(.)\1{7,}") — el crate `regex` de Rust NO soporta
// backreferences (\1) por diseño (los excluyó a propósito para garantizar
// tiempo lineal, a diferencia de PCRE/Python). Esa regex nunca compilaba:
// Regex::new() devolvía Err y el .unwrap() entraba en pánico la PRIMERA vez
// que /nlp/fast recibía cualquier texto no vacío — y como estaba cacheada en
// un OnceLock, si el cierre de inicialización entra en pánico la celda queda
// sin inicializar para siempre, así que volvía a pasar en CADA request
// siguiente. En la práctica esto significa que la ruta rápida de NLP en Rust
// nunca funcionó — cada llamada fallaba y (según cómo la use el lado
// TypeScript) probablemente caía siempre a Python. Detectado con
// `cargo clippy` (lint invalid_regex), confirmado en vivo contra un binario
// de prueba. clippy también marcó una segunda regex con el mismo problema en
// nonsense_re() más abajo.
fn has_repeated_char_run(text: &str, min_run: usize) -> bool {
    let mut chars = text.chars();
    let Some(mut prev) = chars.next() else {
        return false;
    };
    let mut run = 1usize;
    for c in chars {
        if c == prev {
            run += 1;
            if run >= min_run {
                return true;
            }
        } else {
            prev = c;
            run = 1;
        }
    }
    false
}

/// Detecta un patrón corto (1-3 caracteres) repetido consecutivamente
/// `min_repeats` veces o más — reemplaza a la regex `(.{1,3})\1{4,}`
/// (backreference, inválida en el crate `regex`, ver comentario arriba).
/// Solo se llama con textos de <20 caracteres (ver nlp_fast), así que el
/// costo O(n²) en el peor caso es irrelevante en la práctica.
fn has_short_pattern_repeat(text: &str, min_repeats: usize) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    for pat_len in 1..=3usize {
        if pat_len.saturating_mul(min_repeats) > n {
            continue;
        }
        let mut i = 0;
        while i + pat_len * min_repeats <= n {
            let pattern = &chars[i..i + pat_len];
            let mut repeats = 1;
            let mut j = i + pat_len;
            while j + pat_len <= n && &chars[j..j + pat_len] == pattern {
                repeats += 1;
                j += pat_len;
            }
            if repeats >= min_repeats {
                return true;
            }
            i += 1;
        }
    }
    false
}

// ── Las reglas, sin regex ────────────────────────────────────────────────────
//
// Hasta la 9.5 eran expresiones del crate `regex`, que arrastraba
// regex-automata y regex-syntax para seis patrones: listas de palabras
// completas (`\b(…)\b`), la primera palabra del mensaje (`^(…)\b`) y dos
// reglas de caracteres. Escritas a mano dan lo mismo —un test las comparó
// contra las expresiones originales en 200.000 textos— y no compilan nada.

/// Un carácter de palabra, como `\w` con Unicode: letras, dígitos y `_`.
fn de_palabra(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Las palabras del texto, en minúsculas, como las separa `\b`.
fn palabras(texto: &str) -> impl Iterator<Item = String> + '_ {
    texto
        .split(|c: char| !de_palabra(c))
        .filter(|p| !p.is_empty())
        .map(str::to_lowercase)
}

/// La palabra con la que empieza el texto (vacía si empieza con otra cosa) y
/// lo que sigue después de ella.
fn primera_palabra(texto: &str) -> (String, &str) {
    let fin = texto.find(|c: char| !de_palabra(c)).unwrap_or(texto.len());
    (texto[..fin].to_lowercase(), &texto[fin..])
}

/// `^[!#./]\w+`
fn es_comando(texto: &str) -> bool {
    let mut c = texto.chars();
    matches!(c.next(), Some('!' | '#' | '.' | '/')) && c.next().is_some_and(de_palabra)
}

// Las listas estaban MAS CORTAS que los respaldos locales de TypeScript: 13
// contra 35 terminos en insultos, 8 contra 16 en NSFW. Y eso no era solo
// "Rust detecta menos": para un termino que Rust no tenia, /nlp/fast devolvia
// "unknown", el lado TypeScript consultaba a Python, Python contestaba con un
// objeto valido (su vocabulario es saludo/despedida/ayuda/gracias/insulto/
// pregunta, asi que nunca podia decir "insult" ni "nsfw") y el `if (r)` de
// isToxic/isNSFW/isContentSpam daba verdadero -> devolvian false y la regex
// local NUNCA se llegaba a evaluar.
//
// O sea que esos 22 insultos y 8 terminos NSFW quedaban sin moderar, y el
// respaldo local existia sin poder actuar. Se quito el paso por Python (ver
// analyzeIntent en lib/pythonBridge.ts) y aca va la union de las dos listas,
// para que el camino rapido los agarre en sub-milisegundo en vez de depender
// de la regex de TypeScript.
const INSULTOS: &[&str] = &[
    "mierda",
    "idiota",
    "estupido",
    "inutil",
    "asco",
    "pendejo",
    "hdp",
    "ctm",
    "puta",
    "basura",
    "porqueria",
    "malparido",
    "gonorrea",
    "imbecil",
    "verga",
    "chucha",
    "maricon",
    "perra",
    "zorra",
    "carajo",
    "cabron",
    "capullo",
    "cagon",
    "pedorro",
    "pinga",
    "chupame",
    "chupala",
    "hijodeputa",
    "hijueputa",
    "mamahuevo",
    "concha",
    "coño",
    "joto",
    "baboso",
    "naco",
    "faggot",
    "bastard",
    "bitch",
    "motherfucker",
    "asshole",
    "cunt",
];

// Los sufijos van EXPLICITOS, y eso importa: se compara la palabra entera,
// asi que un prefijo suelto no detecta nada. `desnud` estaba en la lista
// original y NUNCA detecto nada: "desnudo" no es "desnud". Lo encontro un test
// que escribi dando por bueno ese mismo razonamiento equivocado para `porn`.
const NSFW: &[&str] = &[
    "nsfw",
    "adulto",
    "xxx",
    "hentai",
    "caliente",
    "erotico",
    "onlyfans",
    "porn",
    "porno",
    "pornos",
    "pornografia",
    "desnudo",
    "desnuda",
    "desnudos",
    "desnudas",
    "nude",
    "nudes",
    "sex",
    "sexo",
    "putita",
    "putito",
];

fn tiene_palabra(texto: &str, lista: &[&str]) -> bool {
    palabras(texto).any(|p| lista.contains(&p.as_str()))
}

/// `base` seguida de una o más letras de `repetibles`: `hola+`, `cha[ou]+`.
fn con_repeticion(p: &str, base: &str, repetibles: &[char]) -> bool {
    p.strip_prefix(base)
        .is_some_and(|r| !r.is_empty() && r.chars().all(|c| repetibles.contains(&c)))
}

/// `^(hola+|ola+|hey+|buenas?|saludos?|hi|hello|wenas?)\b`
fn es_saludo(texto: &str) -> bool {
    let (p, _) = primera_palabra(texto);
    con_repeticion(&p, "hol", &['a'])
        || con_repeticion(&p, "ol", &['a'])
        || con_repeticion(&p, "he", &['y'])
        || matches!(
            p.as_str(),
            "buena" | "buenas" | "saludo" | "saludos" | "hi" | "hello" | "wena" | "wenas"
        )
}

/// `^(cha[ou]+|bye|adios|hasta\s+(luego|pronto)|nos\s+vemos|ciao)\b`
fn es_despedida(texto: &str) -> bool {
    let (p, resto) = primera_palabra(texto);
    if con_repeticion(&p, "cha", &['o', 'u']) || matches!(p.as_str(), "bye" | "adios" | "ciao") {
        return true;
    }
    let siguiente = || {
        let sin_espacio = resto.trim_start();
        (sin_espacio.len() < resto.len()).then(|| primera_palabra(sin_espacio).0)
    };
    match p.as_str() {
        "hasta" => siguiente().is_some_and(|s| s == "luego" || s == "pronto"),
        "nos" => siguiente().is_some_and(|s| s == "vemos"),
        _ => false,
    }
}

/// `^[^aeiouAEIOU\s]{6,}$|^[\W\d]{5,}$`: solo consonantes (y símbolos), 6 o
/// más, o solo símbolos y dígitos, 5 o más. El tercer caso (patrón corto
/// repetido) se resuelve aparte con has_short_pattern_repeat.
fn es_sin_sentido(texto: &str) -> bool {
    let n = texto.chars().count();
    let sin_vocales = texto
        .chars()
        .all(|c| !"aeiouAEIOU".contains(c) && !c.is_whitespace());
    let sin_palabra = texto.chars().all(|c| !de_palabra(c) || c.is_numeric());
    (n >= 6 && sin_vocales) || (n >= 5 && sin_palabra)
}

// ── Request body ──────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct NlpBody {
    pub text: String,
}

// ── Handler ───────────────────────────────────────────────────────────────────

/// Clasifica un texto. Devuelve la intención y su confianza.
///
/// Está separada del handler a propósito: así se puede probar sin montar un
/// `AppState` ni un runtime async. El pipeline va por prioridad, de lo más
/// seguro a lo menos.
///
/// "unknown" significa que no hay certeza suficiente. Hasta la 8.11.0 el lado
/// TypeScript consultaba entonces a Python, pero ese respaldo era peor que
/// nada (ver el comentario de insult_re) y se quitó: ahora cada consumidor cae
/// a su propia regex local, que es lo que siempre quiso hacer.
pub fn classify(text: &str) -> (&'static str, f64) {
    let text = text.trim();

    if text.is_empty() {
        return ("neutral", 1.0);
    }
    if has_repeated_char_run(text, 8) {
        return ("spam", 0.99);
    }
    if es_comando(text) {
        return ("command_attempt", 0.97);
    }
    if tiene_palabra(text, INSULTOS) {
        return ("insult", 0.93);
    }
    if tiene_palabra(text, NSFW) {
        return ("nsfw", 0.93);
    }
    if es_saludo(text) && text.len() < 40 {
        return ("greeting", 0.94);
    }
    if es_despedida(text) && text.len() < 40 {
        return ("farewell", 0.93);
    }
    if text.len() < 20 && (es_sin_sentido(text) || has_short_pattern_repeat(text, 5)) {
        return ("nonsense", 0.91);
    }

    ("unknown", 0.0)
}

pub fn nlp_fast(
    State(_state): State<AppState>,
    Json(body): Json<NlpBody>,
) -> (StatusCode, Json<serde_json::Value>) {
    let (intent, confidence) = classify(&body.text);
    fast_ok(intent, confidence)
}

fn fast_ok(intent: &str, conf: f64) -> (StatusCode, Json<serde_json::Value>) {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok":         true,
            "intent":     intent,
            "confidence": conf,
            "method":     "rule",
            "ts":         Utc::now(),
        })),
    )
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn intent(text: &str) -> &'static str {
        classify(text).0
    }

    #[test]
    fn texto_vacio_es_neutral() {
        assert_eq!(intent(""), "neutral");
        assert_eq!(intent("   "), "neutral");
    }

    #[test]
    fn detecta_los_insultos_que_antes_quedaban_sin_moderar() {
        // Estos 22 estaban en la regex local de TypeScript pero NO en Rust, y
        // por el respaldo de Python la regex local nunca se llegaba a evaluar.
        for t in [
            "imbecil",
            "verga",
            "chucha",
            "maricon",
            "perra",
            "zorra",
            "carajo",
            "cabron",
            "capullo",
            "cagon",
            "pedorro",
            "pinga",
            "chupame",
            "chupala",
            "hijodeputa",
            "hijueputa",
            "mamahuevo",
            "concha",
            "coño",
            "joto",
            "baboso",
            "naco",
            "faggot",
            "bastard",
            "bitch",
            "motherfucker",
            "asshole",
            "cunt",
        ] {
            assert_eq!(intent(t), "insult", "deberia detectar {t:?}");
        }
    }

    #[test]
    fn sigue_detectando_los_insultos_que_ya_tenia() {
        for t in [
            "mierda",
            "idiota",
            "estupido",
            "inutil",
            "asco",
            "pendejo",
            "hdp",
            "ctm",
            "puta",
            "basura",
            "porqueria",
            "malparido",
            "gonorrea",
        ] {
            assert_eq!(intent(t), "insult", "deberia detectar {t:?}");
        }
    }

    #[test]
    fn los_insultos_no_distinguen_mayusculas() {
        assert_eq!(intent("IDIOTA"), "insult");
        assert_eq!(intent("Hijueputa"), "insult");
    }

    #[test]
    fn los_insultos_necesitan_palabra_completa() {
        // \b en los dos extremos: "asco" no debe disparar dentro de "bascoso",
        // ni "sex" dentro de "sexto". Es lo que evita castigar texto inocente.
        assert_eq!(
            intent("una frase larga sin nada raro bascoso aqui"),
            "unknown"
        );
        assert_eq!(
            intent("llegue en el sexto puesto de la tabla final"),
            "unknown"
        );
    }

    #[test]
    fn detecta_nsfw_incluidos_los_terminos_nuevos() {
        for t in [
            "nsfw", "porn", "porno", "xxx", "hentai", "nude", "nudes", "onlyfans", "sexo",
            "putita", "putito", "erotico",
        ] {
            assert_eq!(intent(t), "nsfw", "deberia detectar {t:?}");
        }
        for t in [
            "desnudo",
            "desnuda",
            "desnudos",
            "desnudas",
            "pornos",
            "pornografia",
        ] {
            assert_eq!(intent(t), "nsfw", "deberia detectar {t:?}");
        }
        // Y el prefijo suelto NO: es justo lo que hacia que `desnud`
        // estuviera en la lista original sin llegar a detectar nada.
        assert_eq!(intent("desnud"), "unknown");
    }

    #[test]
    fn el_insulto_gana_al_nsfw_cuando_hay_los_dos() {
        // El orden del pipeline importa y es deliberado: insulto antes que
        // nsfw, porque la consecuencia (aviso y kick al cuarto) es mas dura
        // que la de nsfw (borrar) y no debe quedar tapada.
        assert_eq!(intent("idiota mandame nudes"), "insult");
    }

    #[test]
    fn el_comando_gana_al_insulto() {
        // Un comando con una palabrota adentro sigue siendo un comando: si
        // cayera en "insult", moderacion lo trataria como ofensa y el comando
        // no se ejecutaria.
        assert_eq!(intent("#ban idiota"), "command_attempt");
    }

    #[test]
    fn detecta_comandos_con_los_cuatro_prefijos() {
        for p in ['!', '#', '.', '/'] {
            assert_eq!(intent(&format!("{p}menu")), "command_attempt");
        }
        // El prefijo tiene que estar al principio.
        assert_eq!(intent("mira esto #menu que pasa aca"), "unknown");
    }

    #[test]
    fn detecta_flood_de_caracteres_repetidos() {
        assert_eq!(intent("holaaaaaaaaa"), "spam"); // 9 'a' seguidas
        assert_eq!(intent("aaaaaaaa"), "spam"); // exactamente 8
        assert_ne!(intent("aaaaaaa"), "spam"); // 7, por debajo del umbral
    }

    #[test]
    fn el_flood_gana_a_todo_lo_demas() {
        // Va primero en el pipeline: un saludo con flood es flood.
        assert_eq!(intent("holaaaaaaaaaaa"), "spam");
    }

    #[test]
    fn detecta_saludos_y_despedidas_solo_si_son_cortos() {
        assert_eq!(intent("hola"), "greeting");
        assert_eq!(intent("buenas"), "greeting");
        assert_eq!(intent("chau"), "farewell");
        // El limite de 40 caracteres evita clasificar como saludo un mensaje
        // largo que apenas empieza con "hola".
        assert_eq!(
            intent("hola, te escribo porque tengo una duda bastante larga sobre el bot"),
            "unknown",
        );
    }

    #[test]
    fn un_mensaje_normal_queda_en_unknown() {
        // Y eso esta bien: "unknown" no es un fallo, es "no hay certeza". Cada
        // consumidor del lado TypeScript cae entonces a su propia regex local.
        assert_eq!(
            intent("mañana a las ocho jugamos el partido en la cancha"),
            "unknown"
        );
    }

    #[test]
    fn la_confianza_acompana_a_la_intension() {
        assert_eq!(classify("").1, 1.0);
        assert_eq!(classify("aaaaaaaa").1, 0.99);
        assert_eq!(classify("#menu").1, 0.97);
        assert_eq!(classify("idiota").1, 0.93);
        assert_eq!(classify("un mensaje cualquiera sin nada").1, 0.0);
    }
}
