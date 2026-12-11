// SPDX-License-Identifier: GPL-3.0-or-later
//! net.rs — los pedidos HTTP que hace la Session API, sin reqwest.
//!
//! Hasta la 9.5 los hacía reqwest, que traía 43 crates —hyper, h2, rustls,
//! tower, webpki…— para tres cosas: hablar con la IA local (Cosxamix u
//! Ollama, por `http://` en esta máquina), con la IA en la nube y Bing
//! (`https://`) y mandar alertas. Ahora:
//!
//! - **`http://`**: un cliente HTTP/1.1 propio sobre `TcpStream`.
//!   Una conexión por pedido, `Connection: close`, cuerpo por largo o por
//!   trozos (`chunked`). Para la IA local, que contesta en segundos, abrir la
//!   conexión no se nota.
//! - **`https://`**: se lo pide al bot, que escucha en `127.0.0.1` para eso
//!   (`src/core/rustEgress.ts`) y lo hace con su cliente web. Escribir TLS a
//!   mano no es razonable, y Node ya lo trae. La dirección llega en
//!   `WINSI_EGRESS_URL` y la clave es la de esta API.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::util::b64::B64;

/// Lo más grande que se acepta de una respuesta: una imagen de Bing, con margen.
const MAX_RESPUESTA: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub struct Respuesta {
    pub status: u16,
    /// El `content-type`, vacío si no vino.
    pub tipo: String,
    pub cuerpo: Vec<u8>,
}

impl Respuesta {
    pub fn exito(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.cuerpo).ok()
    }

    pub fn texto(&self) -> String {
        String::from_utf8_lossy(&self.cuerpo).into_owned()
    }
}

/// Un pedido. `Pedido::get(url)` o `Pedido::post(url)`, y después lo que haga falta.
pub struct Pedido {
    metodo: &'static str,
    url: String,
    cabeceras: Vec<(String, String)>,
    cuerpo: Option<Vec<u8>>,
    timeout: Duration,
}

impl Pedido {
    pub fn get(url: impl Into<String>) -> Self {
        Self::nuevo("GET", url)
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self::nuevo("POST", url)
    }

    fn nuevo(metodo: &'static str, url: impl Into<String>) -> Self {
        Pedido {
            metodo,
            url: url.into(),
            cabeceras: Vec::new(),
            cuerpo: None,
            timeout: Duration::from_secs(30),
        }
    }

    pub fn cabecera(mut self, k: &str, v: impl Into<String>) -> Self {
        self.cabeceras.push((k.to_string(), v.into()));
        self
    }

    pub fn json(self, v: &serde_json::Value) -> Self {
        let mut p = self.cabecera("Content-Type", "application/json");
        p.cuerpo = Some(serde_json::to_vec(v).unwrap_or_default());
        p
    }

    pub fn cuerpo(mut self, b: impl Into<Vec<u8>>) -> Self {
        self.cuerpo = Some(b.into());
        self
    }

    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    /// Lo manda. `Err` solo si no hubo respuesta (red, timeout, URL rara): un
    /// 4xx o 5xx es una `Respuesta` con ese status.
    pub fn enviar(self) -> Result<Respuesta, String> {
        if self.url.starts_with("http://") {
            local(&self)
        } else if self.url.starts_with("https://") {
            por_el_bot(self)
        } else {
            Err(format!("URL no soportada: {}", self.url))
        }
    }
}

/// Un pedido a `http://`, con su timeout. Aparte de `enviar` para que el
/// puente al bot, que también es `http://`, no la llame en círculo.
fn local(p: &Pedido) -> Result<Respuesta, String> {
    directo(p)
}

/// `http://host[:puerto]/ruta?query` → (host, puerto, ruta).
pub fn partir_url(url: &str) -> Result<(String, u16, String), String> {
    let resto = url.strip_prefix("http://").ok_or("no es http://")?;
    let (autoridad, ruta) = match resto.find('/') {
        Some(i) => (&resto[..i], &resto[i..]),
        None => (resto, "/"),
    };
    let (host, puerto) = if let Some(v6) = autoridad.strip_prefix('[') {
        let (h, r) = v6.split_once(']').ok_or("IPv6 sin cerrar")?;
        let p = r
            .strip_prefix(':')
            .map(str::parse)
            .transpose()
            .map_err(|_| "puerto inválido")?;
        (h.to_string(), p.unwrap_or(80))
    } else {
        match autoridad.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().map_err(|_| "puerto inválido")?),
            None => (autoridad.to_string(), 80),
        }
    };
    if host.is_empty() {
        return Err("sin host".into());
    }
    Ok((host, puerto, ruta.to_string()))
}

fn directo(p: &Pedido) -> Result<Respuesta, String> {
    let (host, puerto, ruta) = partir_url(&p.url)?;
    let mut pedido = format!(
        "{} {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nUser-Agent: winsibot-session-api\r\nAccept: */*\r\n",
        p.metodo, ruta, host, puerto
    );
    for (k, v) in &p.cabeceras {
        // Un salto de línea en una cabecera sería otra cabecera: no se manda.
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            return Err(format!("cabecera inválida: {k}"));
        }
        pedido.push_str(&format!("{k}: {v}\r\n"));
    }
    let cuerpo = p.cuerpo.as_deref().unwrap_or_default();
    if p.cuerpo.is_some() || p.metodo != "GET" {
        pedido.push_str(&format!("Content-Length: {}\r\n", cuerpo.len()));
    }
    pedido.push_str("\r\n");
    // El tope es para todo el pedido: antes de cada paso se ve cuánto queda.
    let fin = Instant::now() + p.timeout;
    let vencido = || format!("timeout de {} s", p.timeout.as_secs_f32());
    let queda = || match fin.saturating_duration_since(Instant::now()) {
        Duration::ZERO => Err(vencido()),
        d => Ok(d),
    };
    let error = |e: std::io::Error| match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => vencido(),
        _ => e.to_string(),
    };
    let mut s = conectar(&host, puerto, &queda, &error)?;
    let _ = s.set_nodelay(true);
    s.set_write_timeout(Some(queda()?)).map_err(error)?;
    s.write_all(pedido.as_bytes()).map_err(error)?;
    s.write_all(cuerpo).map_err(error)?;

    let mut crudo = Vec::new();
    let mut trozo = [0u8; 16 * 1024];
    loop {
        s.set_read_timeout(Some(queda()?)).map_err(error)?;
        let n = s.read(&mut trozo).map_err(error)?;
        if n == 0 {
            break;
        }
        crudo.extend_from_slice(&trozo[..n]);
        if crudo.len() > MAX_RESPUESTA {
            return Err("respuesta demasiado grande".into());
        }
        // Con el largo conocido no hace falta esperar a que cierre.
        if let Some(listo) = completa(&crudo) {
            crudo.truncate(listo);
            break;
        }
    }
    leer_respuesta(&crudo)
}

/// Se conecta a la primera dirección del nombre que conteste: las IPv4
/// primero, porque `localhost` da también `::1` y la IA local no escucha ahí.
fn conectar(
    host: &str,
    puerto: u16,
    queda: &dyn Fn() -> Result<Duration, String>,
    error: &dyn Fn(std::io::Error) -> String,
) -> Result<TcpStream, String> {
    let mut dirs: Vec<_> = (host, puerto)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .collect();
    dirs.sort_by_key(|d| d.is_ipv6());
    let mut ultimo = format!("{host} no tiene dirección");
    for d in dirs {
        match TcpStream::connect_timeout(&d, queda()?) {
            Ok(s) => return Ok(s),
            Err(e) => ultimo = error(e),
        }
    }
    Err(ultimo)
}

/// Si ya llegó la respuesta entera con `Content-Length`, cuántos bytes ocupa.
fn completa(crudo: &[u8]) -> Option<usize> {
    let fin = crudo.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let cabeza = std::str::from_utf8(&crudo[..fin]).ok()?;
    let largo = cabecera(cabeza, "content-length")?.parse::<usize>().ok()?;
    (crudo.len() >= fin + largo).then_some(fin + largo)
}

fn cabecera<'a>(cabeza: &'a str, nombre: &str) -> Option<&'a str> {
    cabeza.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(nombre).then(|| v.trim())
    })
}

/// Una respuesta HTTP/1.x entera: status, cabeceras y cuerpo.
pub fn leer_respuesta(crudo: &[u8]) -> Result<Respuesta, String> {
    let fin = crudo
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("respuesta sin cabeceras")?
        + 4;
    let cabeza = std::str::from_utf8(&crudo[..fin]).map_err(|_| "cabeceras no UTF-8")?;
    let status = cabeza
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("línea de estado inválida")?;
    let tipo = cabecera(cabeza, "content-type").unwrap_or("").to_string();
    let resto = &crudo[fin..];
    let cuerpo = if cabecera(cabeza, "transfer-encoding")
        .is_some_and(|t| t.eq_ignore_ascii_case("chunked"))
    {
        de_trozos(resto)?
    } else if let Some(n) = cabecera(cabeza, "content-length").and_then(|n| n.parse::<usize>().ok())
    {
        resto
            .get(..n)
            .ok_or("cuerpo más corto que su Content-Length")?
            .to_vec()
    } else {
        resto.to_vec()
    };
    Ok(Respuesta {
        status,
        tipo,
        cuerpo,
    })
}

/// `Transfer-Encoding: chunked`: largo en hexadecimal, CRLF, datos, CRLF…, hasta un 0.
fn de_trozos(mut d: &[u8]) -> Result<Vec<u8>, String> {
    let mut salida = Vec::new();
    loop {
        let fin = d
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("trozo sin largo")?;
        let linea = std::str::from_utf8(&d[..fin]).map_err(|_| "largo de trozo inválido")?;
        let largo = usize::from_str_radix(linea.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "largo de trozo inválido")?;
        d = &d[fin + 2..];
        if largo == 0 {
            return Ok(salida);
        }
        salida.extend_from_slice(d.get(..largo).ok_or("trozo cortado")?);
        d = d.get(largo + 2..).ok_or("trozo cortado")?;
    }
}

/// Lo que va a `https://`, por el bot (ver el comentario del módulo).
fn por_el_bot(p: Pedido) -> Result<Respuesta, String> {
    let salida =
        std::env::var("WINSI_EGRESS_URL").unwrap_or_else(|_| "http://127.0.0.1:4003".into());
    let clave = std::env::var("SESSION_API_KEY").unwrap_or_default();
    let cabeceras: serde_json::Map<String, serde_json::Value> = p
        .cabeceras
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::Value::from(v.as_str())))
        .collect();
    let mut pedido = serde_json::json!({
        "metodo": p.metodo,
        "url": p.url,
        "cabeceras": cabeceras,
        "timeout_ms": p.timeout.as_millis() as u64,
    });
    if let Some(c) = &p.cuerpo {
        pedido["cuerpo_b64"] = B64.encode(c).into();
    }
    let puente = Pedido::post(format!("{salida}/red"))
        .cabecera("x-api-key", clave)
        .json(&pedido)
        .timeout(p.timeout + Duration::from_secs(5));
    let r = local(&puente)
        .map_err(|e| format!("el bot no está escuchando para salir a internet ({e})"))?;
    let j = r
        .json()
        .ok_or_else(|| format!("el bot contestó {} sin JSON", r.status))?;
    if j.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(j
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("sin respuesta")
            .to_string());
    }
    Ok(Respuesta {
        status: j.get("status").and_then(|s| s.as_u64()).unwrap_or(0) as u16,
        tipo: j
            .get("tipo")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string(),
        cuerpo: B64
            .decode(j.get("cuerpo_b64").and_then(|c| c.as_str()).unwrap_or(""))
            .map_err(|e| e.to_string())?,
    })
}

/// Baja `url` (https) a `destino` sin pasar por la memoria: lo escribe el bot,
/// por partes. Para los modelos de visión, de hasta 168 MB. Devuelve los bytes.
pub fn descargar(url: &str, destino: &std::path::Path) -> Result<u64, String> {
    let salida =
        std::env::var("WINSI_EGRESS_URL").unwrap_or_else(|_| "http://127.0.0.1:4003".into());
    let clave = std::env::var("SESSION_API_KEY").unwrap_or_default();
    let absoluto = std::path::absolute(destino).map_err(|e| e.to_string())?;
    let puente = Pedido::post(format!("{salida}/descargar"))
        .cabecera("x-api-key", clave)
        .json(&serde_json::json!({ "url": url, "destino": absoluto.to_string_lossy() }))
        // Una descarga grande en una conexión lenta: sin un tope corto.
        .timeout(Duration::from_secs(3 * 3600));
    let r = local(&puente)
        .map_err(|e| format!("el bot no está escuchando para salir a internet ({e})"))?;
    let j = r
        .json()
        .ok_or_else(|| format!("el bot contestó {} sin JSON", r.status))?;
    if j.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(j
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("sin respuesta")
            .to_string());
    }
    Ok(j.get("bytes").and_then(|b| b.as_u64()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parte_las_url() {
        assert_eq!(
            partir_url("http://127.0.0.1:11435/v1/chat").unwrap(),
            ("127.0.0.1".into(), 11435, "/v1/chat".into())
        );
        assert_eq!(
            partir_url("http://localhost").unwrap(),
            ("localhost".into(), 80, "/".into())
        );
        assert_eq!(
            partir_url("http://[::1]:8080/x?y=1").unwrap(),
            ("::1".into(), 8080, "/x?y=1".into())
        );
        assert!(partir_url("http://:80/").is_err());
        assert!(partir_url("http://h:abc/").is_err());
    }

    #[test]
    fn lee_respuestas_con_largo_con_trozos_y_hasta_el_cierre() {
        let r = leer_respuesta(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\n{\"a\":1}").unwrap();
        assert_eq!((r.status, r.tipo.as_str()), (200, "application/json"));
        assert_eq!(r.json().unwrap()["a"], 1);

        let r = leer_respuesta(b"HTTP/1.1 404 Not Found\r\ntransfer-encoding: chunked\r\n\r\n4\r\nhola\r\n6;x=y\r\n mundo\r\n0\r\n\r\n").unwrap();
        assert_eq!(r.status, 404);
        assert_eq!(r.texto(), "hola mundo");

        let r = leer_respuesta(b"HTTP/1.0 200 OK\r\n\r\nhasta el cierre").unwrap();
        assert_eq!(r.texto(), "hasta el cierre");

        assert!(leer_respuesta(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\ncorto").is_err());
        assert!(leer_respuesta(b"basura").is_err());
    }

    #[test]
    fn habla_con_un_servidor_de_verdad() {
        use crate::http::server::routing::post;
        let app = crate::http::server::Router::new()
            .route("/eco", post(|cuerpo: String| format!("eco: {cuerpo}")))
            .with_state(());
        let escucha = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = escucha.local_addr().unwrap();
        std::thread::spawn(move || crate::http::server::serve(escucha, app));
        let r = Pedido::post(format!("http://{dir}/eco"))
            .cuerpo("hola")
            .enviar()
            .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.texto(), "eco: hola");
        let r = Pedido::get(format!("http://{dir}/no-existe"))
            .enviar()
            .unwrap();
        assert_eq!(r.status, 404);
    }

    #[test]
    fn un_timeout_corta() {
        // Un servidor que acepta y no contesta nunca.
        let escucha = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = escucha.local_addr().unwrap();
        std::thread::spawn(move || {
            let _s = escucha.accept();
            std::thread::sleep(Duration::from_secs(10));
        });
        let e = Pedido::get(format!("http://{dir}/"))
            .timeout(Duration::from_millis(200))
            .enviar()
            .unwrap_err();
        assert!(e.contains("timeout"), "{e}");
    }

    /// De punta a punta, con el bot escuchando: `cargo test -- --ignored
    /// por_el_bot`, con `WINSI_EGRESS_URL` y `SESSION_API_KEY` del canal.
    #[test]
    #[ignore]
    fn por_el_bot_de_verdad() {
        let r = Pedido::get("https://example.com/").enviar().unwrap();
        assert_eq!(r.status, 200);
        assert!(r.tipo.contains("text/html"), "{}", r.tipo);
        assert!(r.texto().contains("Example Domain"));
        let tmp = std::env::temp_dir().join("winsi-red-descarga.tmp");
        let bytes = descargar("https://example.com/", &tmp).unwrap();
        assert_eq!(bytes, std::fs::metadata(&tmp).unwrap().len());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn una_cabecera_con_salto_de_linea_no_se_manda() {
        let e = Pedido::get("http://127.0.0.1:9/")
            .cabecera("X", "a\r\nInyectada: 1")
            .enviar()
            .unwrap_err();
        assert!(e.contains("cabecera inválida"), "{e}");
    }
}
