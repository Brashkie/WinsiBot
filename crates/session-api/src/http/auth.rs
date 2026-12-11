use crate::http::server::{http::StatusCode, response::IntoResponse, Guardia, Json, Request};
use std::sync::Arc;

/// La guardia de las rutas protegidas: el pedido trae `x-api-key` con la
/// clave, o se contesta 401.
pub fn require_api_key(api_key: String) -> Guardia {
    Arc::new(move |request: &Request| {
        let provided = request.headers().get("x-api-key").unwrap_or("");
        if constant_time_eq(provided, &api_key) {
            return Ok(());
        }
        crate::warn!(
            ip = ?request.headers().get("x-forwarded-for"),
            "Intento con API key inválida"
        );
        Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "ok": false, "error": "API key inválida o faltante" })),
        )
            .into_response())
    })
}

/// Si `provided` es la clave, en un tiempo que depende solo de la clave real.
///
/// Hasta la 9.3 salía antes si los largos eran distintos: midiendo cuánto
/// tardaba, se podía averiguar el largo de la clave. Ahora siempre se recorre
/// la clave entera —que es fija— y la diferencia de largos entra en la misma
/// cuenta, sin un `if`.
fn constant_time_eq(provided: &str, expected: &str) -> bool {
    let (a, b) = (provided.as_bytes(), expected.as_bytes());
    let mut diferencia = (a.len() ^ b.len()) as u64;
    for (i, &y) in b.iter().enumerate() {
        let x = a.get(i).copied().unwrap_or(0);
        diferencia |= u64::from(x ^ y);
    }
    diferencia == 0
}

#[cfg(test)]
mod tests {
    use super::constant_time_eq;

    #[test]
    fn compara_bien_con_cualquier_largo() {
        let clave = "0123456789abcdef0123456789abcdef";
        assert!(constant_time_eq(clave, clave));
        for otra in [
            "",
            "0",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdeF",
            "0123456789abcdef0123456789abcdef0",
            "x",
        ] {
            assert!(!constant_time_eq(otra, clave), "{otra:?}");
        }
        // Un prefijo de la clave con ceros al final no la iguala.
        let mut con_ceros = clave[..16].to_string();
        con_ceros.push_str(&"\0".repeat(16));
        assert!(!constant_time_eq(&con_ceros, clave));
        assert!(!constant_time_eq(clave, ""));
    }
}
