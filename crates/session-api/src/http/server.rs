//! Servidor HTTP/1.1 propio: lo que la Session API usaba de axum, sin axum.
//!
//! Hasta la 9.5 estaban axum, hyper, tower y su séquito: 30 crates que solo
//! traía axum, para un servidor que escucha en 127.0.0.1 y al que le habla un
//! solo cliente, el bot. Este módulo hace lo que de verdad se usaba:
//!
//! - HTTP/1.1 con keep-alive, cuerpos con `Content-Length` o en trozos, y
//!   `Expect: 100-continue`.
//! - Rutas fijas y con un parámetro (`/subbots/:id`), por método.
//! - Los extractores con la misma forma que en axum —`State(s)`, `Json(x)`,
//!   `Query(q)`, `Path(p)`, `Bytes`, `String`, `Option<_>`—, así que los
//!   handlers no cambiaron: solo el `use`.
//! - Límite de cuerpo por ruta (2 MB por defecto, como axum), tope de tiempo
//!   por pedido (408), rutas protegidas por una función (la API key) y un
//!   aviso por cada respuesta (para contar los errores).
//!
//! El cuerpo se lee entero antes de llamar al handler: los pedidos del bot
//! son JSON chicos o una imagen, nunca un stream.
//!
//! Cada conexión es un hilo, y los handlers, funciones comunes: el bot abre
//! unas pocas y las reutiliza. El tope de cada pedido lo mira un hilo aparte
//! ([`vigilar`]), que contesta el 408 por la conexión del que se colgó.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;

// ── Códigos y cabeceras ──────────────────────────────────────────────────────

pub mod http {
    /// Un código de estado HTTP.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct StatusCode(u16);

    impl StatusCode {
        pub const CONTINUE: Self = Self(100);
        pub const OK: Self = Self(200);
        pub const BAD_REQUEST: Self = Self(400);
        pub const UNAUTHORIZED: Self = Self(401);
        pub const NOT_FOUND: Self = Self(404);
        pub const METHOD_NOT_ALLOWED: Self = Self(405);
        pub const REQUEST_TIMEOUT: Self = Self(408);
        pub const PAYLOAD_TOO_LARGE: Self = Self(413);
        pub const UNPROCESSABLE_ENTITY: Self = Self(422);
        pub const TOO_MANY_REQUESTS: Self = Self(429);
        pub const REQUEST_HEADER_FIELDS_TOO_LARGE: Self = Self(431);
        pub const INTERNAL_SERVER_ERROR: Self = Self(500);
        pub const NOT_IMPLEMENTED: Self = Self(501);
        pub const SERVICE_UNAVAILABLE: Self = Self(503);

        pub const fn as_u16(self) -> u16 {
            self.0
        }

        pub const fn is_success(self) -> bool {
            self.0 >= 200 && self.0 < 300
        }

        pub const fn motivo(self) -> &'static str {
            match self.0 {
                100 => "Continue",
                200 => "OK",
                400 => "Bad Request",
                401 => "Unauthorized",
                404 => "Not Found",
                405 => "Method Not Allowed",
                408 => "Request Timeout",
                413 => "Payload Too Large",
                422 => "Unprocessable Entity",
                429 => "Too Many Requests",
                431 => "Request Header Fields Too Large",
                500 => "Internal Server Error",
                501 => "Not Implemented",
                503 => "Service Unavailable",
                _ => "",
            }
        }
    }

    pub mod header {
        pub const CONTENT_TYPE: &str = "content-type";
    }
}

pub use http::StatusCode;

// ── Respuestas ───────────────────────────────────────────────────────────────

pub mod response {
    use super::StatusCode;
    use serde::Serialize;

    /// Una respuesta completa: código, cabeceras y cuerpo.
    #[derive(Debug)]
    pub struct Response {
        pub(super) estado: StatusCode,
        pub(super) cabeceras: Vec<(&'static str, String)>,
        pub(super) cuerpo: Vec<u8>,
    }

    impl Response {
        pub fn new(estado: StatusCode, tipo: Option<&str>, cuerpo: Vec<u8>) -> Self {
            let cabeceras = tipo
                .map(|t| vec![("content-type", t.to_string())])
                .unwrap_or_default();
            Self {
                estado,
                cabeceras,
                cuerpo,
            }
        }

        pub fn status(&self) -> StatusCode {
            self.estado
        }

        pub fn cuerpo(&self) -> &[u8] {
            &self.cuerpo
        }

        pub fn cabecera(&self, nombre: &str) -> Option<&str> {
            self.cabeceras
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(nombre))
                .map(|(_, v)| v.as_str())
        }
    }

    /// Lo que un handler puede devolver.
    pub trait IntoResponse {
        fn into_response(self) -> Response;
    }

    impl IntoResponse for Response {
        fn into_response(self) -> Response {
            self
        }
    }

    impl IntoResponse for StatusCode {
        fn into_response(self) -> Response {
            Response::new(self, None, Vec::new())
        }
    }

    impl IntoResponse for () {
        fn into_response(self) -> Response {
            StatusCode::OK.into_response()
        }
    }

    impl IntoResponse for String {
        fn into_response(self) -> Response {
            Response::new(
                StatusCode::OK,
                Some("text/plain; charset=utf-8"),
                self.into_bytes(),
            )
        }
    }

    impl IntoResponse for &'static str {
        fn into_response(self) -> Response {
            self.to_string().into_response()
        }
    }

    impl IntoResponse for Vec<u8> {
        fn into_response(self) -> Response {
            Response::new(StatusCode::OK, Some("application/octet-stream"), self)
        }
    }

    /// Un cuerpo JSON: como extractor lo lee del pedido, como respuesta lo
    /// escribe.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Json<T>(pub T);

    impl<T: Serialize> IntoResponse for Json<T> {
        fn into_response(self) -> Response {
            match serde_json::to_vec(&self.0) {
                Ok(v) => Response::new(StatusCode::OK, Some("application/json"), v),
                Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
            }
        }
    }

    impl<R: IntoResponse> IntoResponse for (StatusCode, R) {
        fn into_response(self) -> Response {
            let mut r = self.1.into_response();
            r.estado = self.0;
            r
        }
    }

    impl<R: IntoResponse, const N: usize> IntoResponse for ([(&'static str, &'static str); N], R) {
        fn into_response(self) -> Response {
            let mut r = self.1.into_response();
            for (nombre, valor) in self.0 {
                r.cabeceras.retain(|(n, _)| !n.eq_ignore_ascii_case(nombre));
                r.cabeceras.push((nombre, valor.to_string()));
            }
            r
        }
    }

    impl<A: IntoResponse, B: IntoResponse> IntoResponse for Result<A, B> {
        fn into_response(self) -> Response {
            match self {
                Ok(a) => a.into_response(),
                Err(b) => b.into_response(),
            }
        }
    }
}

pub use response::{IntoResponse, Json, Response};

// ── Pedidos y extractores ────────────────────────────────────────────────────

/// Un pedido ya leído entero.
#[derive(Debug, Default)]
pub struct Request {
    pub metodo: String,
    pub ruta: String,
    pub consulta: String,
    pub cabeceras: Vec<(String, String)>,
    pub cuerpo: Vec<u8>,
    /// El valor del segmento `:algo` de la ruta, si la ruta tiene uno.
    pub parametro: Option<String>,
}

impl Request {
    pub fn headers(&self) -> Cabeceras<'_> {
        Cabeceras(&self.cabeceras)
    }
}

/// Las cabeceras de un pedido, con nombres en minúscula.
#[derive(Debug, Clone, Copy)]
pub struct Cabeceras<'a>(&'a [(String, String)]);

impl<'a> Cabeceras<'a> {
    pub fn get(&self, nombre: &str) -> Option<&'a str> {
        self.0
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(nombre))
            .map(|(_, v)| v.as_str())
    }
}

pub mod extract {
    pub use super::response::Json;
    pub use super::Request;

    /// El estado compartido de la app.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct State<S>(pub S);

    /// La consulta (`?a=1&b=x`), deserializada.
    #[derive(Debug, Clone, Default)]
    pub struct Query<T>(pub T);

    /// El parámetro de la ruta (`/subbots/:id`), deserializado.
    #[derive(Debug, Clone, Default)]
    pub struct Path<T>(pub T);

    /// El límite de cuerpo de una ruta (2 MB si no se pone otro).
    #[derive(Debug, Clone, Copy)]
    pub struct DefaultBodyLimit(pub(super) usize);

    impl DefaultBodyLimit {
        pub const fn max(bytes: usize) -> Self {
            Self(bytes)
        }
    }
}

pub use extract::{DefaultBodyLimit, Path, Query, State};

pub mod body {
    /// El cuerpo crudo.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Bytes(pub Vec<u8>);

    impl std::ops::Deref for Bytes {
        type Target = [u8];
        fn deref(&self) -> &[u8] {
            &self.0
        }
    }

    impl From<Bytes> for Vec<u8> {
        fn from(b: Bytes) -> Self {
            b.0
        }
    }
}

pub use body::Bytes;

/// Lo que se puede sacar de un pedido para pasárselo a un handler.
pub trait FromRequest<S>: Sized {
    fn desde(pedido: &mut Request, estado: &S) -> Result<Self, Response>;
}

fn rechazo(estado: StatusCode, texto: String) -> Response {
    Response::new(
        estado,
        Some("text/plain; charset=utf-8"),
        texto.into_bytes(),
    )
}

impl<S: Clone> FromRequest<S> for State<S> {
    fn desde(_: &mut Request, estado: &S) -> Result<Self, Response> {
        Ok(State(estado.clone()))
    }
}

impl<S, T: DeserializeOwned> FromRequest<S> for Json<T> {
    fn desde(p: &mut Request, _: &S) -> Result<Self, Response> {
        serde_json::from_slice(&p.cuerpo).map(Json).map_err(|e| {
            // Como axum: 422 si el JSON está bien pero no encaja en el tipo,
            // 400 si ni siquiera es JSON.
            let estado = if e.is_data() {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::BAD_REQUEST
            };
            rechazo(
                estado,
                format!("Failed to deserialize the JSON body into the target type: {e}"),
            )
        })
    }
}

impl<S, T: DeserializeOwned> FromRequest<S> for Query<T> {
    fn desde(p: &mut Request, _: &S) -> Result<Self, Response> {
        let pares = p.consulta.split('&').filter(|s| !s.is_empty()).map(|par| {
            let (k, v) = par.split_once('=').unwrap_or((par, ""));
            (decodificar(k, true), consulta::Valor(decodificar(v, true)))
        });
        let mapa = serde::de::value::MapDeserializer::<_, serde::de::value::Error>::new(pares);
        T::deserialize(mapa).map(Query).map_err(|e| {
            rechazo(
                StatusCode::BAD_REQUEST,
                format!("Failed to deserialize query string: {e}"),
            )
        })
    }
}

impl<S, T: DeserializeOwned> FromRequest<S> for Path<T> {
    fn desde(p: &mut Request, _: &S) -> Result<Self, Response> {
        let Some(v) = p.parametro.as_deref() else {
            return Err(rechazo(
                StatusCode::INTERNAL_SERVER_ERROR,
                "la ruta no tiene parámetro".into(),
            ));
        };
        T::deserialize(consulta::Valor(decodificar(v, false)))
            .map(Path)
            .map_err(|e| rechazo(StatusCode::BAD_REQUEST, format!("Invalid URL: {e}")))
    }
}

impl<S> FromRequest<S> for Bytes {
    fn desde(p: &mut Request, _: &S) -> Result<Self, Response> {
        Ok(Bytes(std::mem::take(&mut p.cuerpo)))
    }
}

impl<S> FromRequest<S> for String {
    fn desde(p: &mut Request, _: &S) -> Result<Self, Response> {
        String::from_utf8(std::mem::take(&mut p.cuerpo)).map_err(|_| {
            rechazo(
                StatusCode::BAD_REQUEST,
                "Request body didn't contain valid UTF-8".into(),
            )
        })
    }
}

impl<S, T: FromRequest<S>> FromRequest<S> for Option<T> {
    fn desde(p: &mut Request, estado: &S) -> Result<Self, Response> {
        Ok(T::desde(p, estado).ok())
    }
}

/// `%41` → `A`; en la consulta, `+` es un espacio. Lo que no sea UTF-8 queda
/// con el carácter de reemplazo.
fn decodificar(s: &str, mas_es_espacio: bool) -> String {
    if !s
        .bytes()
        .any(|b| b == b'%' || (mas_es_espacio && b == b'+'))
    {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match (hex(b[i + 1]), hex(b[i + 2])) {
                    (Some(a), Some(c)) => {
                        out.push((a * 16 + c) as u8);
                        i += 3;
                        continue;
                    }
                    _ => out.push(b'%'),
                }
            }
            b'+' if mas_es_espacio => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Un valor de la consulta o de la ruta: texto que se convierte al tipo que
/// pida el campo (número, booleano, enum, `Option`).
mod consulta {
    use serde::de::{self, IntoDeserializer, Visitor};

    pub struct Valor(pub String);

    impl<'de> IntoDeserializer<'de, de::value::Error> for Valor {
        type Deserializer = Self;
        fn into_deserializer(self) -> Self {
            self
        }
    }

    macro_rules! numeros {
        ($($metodo:ident $visita:ident $t:ty),* $(,)?) => {$(
            fn $metodo<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
                match self.0.trim().parse::<$t>() {
                    Ok(n) => v.$visita(n),
                    Err(_) => Err(de::Error::custom(format_args!("valor inválido: {:?}", self.0))),
                }
            }
        )*};
    }

    impl<'de> de::Deserializer<'de> for Valor {
        type Error = de::value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            v.visit_string(self.0)
        }

        fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, Self::Error> {
            v.visit_some(self)
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            v: V,
        ) -> Result<V::Value, Self::Error> {
            v.visit_newtype_struct(self)
        }

        fn deserialize_enum<V: Visitor<'de>>(
            self,
            nombre: &'static str,
            variantes: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Self::Error> {
            de::value::StringDeserializer::<Self::Error>::new(self.0)
                .deserialize_enum(nombre, variantes, v)
        }

        numeros! {
            deserialize_bool visit_bool bool,
            deserialize_u8 visit_u8 u8, deserialize_u16 visit_u16 u16,
            deserialize_u32 visit_u32 u32, deserialize_u64 visit_u64 u64,
            deserialize_i8 visit_i8 i8, deserialize_i16 visit_i16 i16,
            deserialize_i32 visit_i32 i32, deserialize_i64 visit_i64 i64,
            deserialize_f32 visit_f32 f32, deserialize_f64 visit_f64 f64,
        }

        serde::forward_to_deserialize_any! {
            char str string bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
        }
    }
}

// ── Handlers ─────────────────────────────────────────────────────────────────

type Manejador<S> = Arc<dyn Fn(Request, S) -> Response + Send + Sync>;

/// Una función cuyos argumentos son extractores y cuyo resultado es una
/// respuesta.
pub trait Handler<T, S>: Clone + Send + Sync + 'static {
    fn llamar(self, pedido: Request, estado: S) -> Response;
}

macro_rules! handler {
    ($($T:ident),*) => {
        #[allow(non_snake_case, unused_mut, unused_variables)]
        impl<F, R, S, $($T,)*> Handler<($($T,)*), S> for F
        where
            F: Fn($($T),*) -> R + Clone + Send + Sync + 'static,
            R: IntoResponse,
            S: Send + Sync + 'static,
            $($T: FromRequest<S> + Send,)*
        {
            fn llamar(self, mut pedido: Request, estado: S) -> Response {
                $(let $T = match $T::desde(&mut pedido, &estado) {
                    Ok(v) => v,
                    Err(r) => return r,
                };)*
                drop(pedido);
                drop(estado);
                self($($T),*).into_response()
            }
        }
    };
}

handler!();
handler!(T1);
handler!(T1, T2);
handler!(T1, T2, T3);
handler!(T1, T2, T3, T4);

// ── Rutas ────────────────────────────────────────────────────────────────────

pub mod routing {
    use super::*;

    /// Los handlers de una ruta, por método, y su límite de cuerpo.
    pub struct MethodRouter<S> {
        pub(super) metodos: Vec<(&'static str, Manejador<S>)>,
        pub(super) limite: Option<usize>,
    }

    impl<S> Clone for MethodRouter<S> {
        fn clone(&self) -> Self {
            Self {
                metodos: self.metodos.clone(),
                limite: self.limite,
            }
        }
    }

    fn envolver<H: Handler<T, S>, T, S: 'static>(h: H) -> Manejador<S> {
        Arc::new(move |p, s| h.clone().llamar(p, s))
    }

    macro_rules! metodos {
        ($($nombre:ident $verbo:literal),*) => {
            $(
                pub fn $nombre<H: Handler<T, S>, T, S: 'static>(h: H) -> MethodRouter<S> {
                    MethodRouter { metodos: vec![($verbo, envolver(h))], limite: None }
                }
            )*

            impl<S: 'static> MethodRouter<S> {
                $(
                    pub fn $nombre<H: Handler<T, S>, T>(mut self, h: H) -> Self {
                        self.metodos.push(($verbo, envolver(h)));
                        self
                    }
                )*

                /// El límite de cuerpo de esta ruta.
                pub fn layer(mut self, limite: DefaultBodyLimit) -> Self {
                    self.limite = Some(limite.0);
                    self
                }
            }
        };
    }

    metodos!(get "GET", post "POST", put "PUT", patch "PATCH", delete "DELETE");
}

pub use routing::{delete, get, patch, post, put, MethodRouter};

/// Lo que decide si un pedido pasa (la API key); si no, la respuesta.
pub type Guardia = Arc<dyn Fn(&Request) -> Result<(), Response> + Send + Sync>;

struct Ruta<S> {
    /// Los segmentos; `None` es el parámetro.
    segmentos: Vec<Option<String>>,
    metodos: MethodRouter<S>,
    guardia: Option<Guardia>,
}

/// Las rutas de la app.
pub struct Router<S> {
    rutas: Vec<Ruta<S>>,
}

impl<S> Default for Router<S> {
    fn default() -> Self {
        Self { rutas: Vec::new() }
    }
}

impl<S: 'static> Router<S> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn route(mut self, ruta: &str, metodos: MethodRouter<S>) -> Self {
        let segmentos = ruta
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.starts_with(':') {
                    None
                } else {
                    Some(s.to_string())
                }
            })
            .collect();
        self.rutas.push(Ruta {
            segmentos,
            metodos,
            guardia: None,
        });
        self
    }

    pub fn merge(mut self, otro: Router<S>) -> Self {
        self.rutas.extend(otro.rutas);
        self
    }

    /// Todas las rutas que hay hasta acá pasan primero por `guardia`.
    pub fn proteger(mut self, guardia: Guardia) -> Self {
        for r in &mut self.rutas {
            r.guardia = Some(guardia.clone());
        }
        self
    }

    pub fn with_state(self, estado: S) -> App<S> {
        let mut fijas = HashMap::new();
        let mut con_parametro = Vec::new();
        for (i, r) in self.rutas.iter().enumerate() {
            if r.segmentos.iter().all(Option::is_some) {
                let clave: Vec<&str> = r.segmentos.iter().flatten().map(String::as_str).collect();
                fijas.insert(format!("/{}", clave.join("/")), i);
            } else {
                con_parametro.push(i);
            }
        }
        App {
            rutas: self.rutas,
            fijas,
            con_parametro,
            estado,
            tope: Duration::from_secs(30),
            al_responder: None,
        }
    }
}

/// Las rutas con su estado, listas para servir.
pub struct App<S> {
    rutas: Vec<Ruta<S>>,
    fijas: HashMap<String, usize>,
    con_parametro: Vec<usize>,
    estado: S,
    tope: Duration,
    al_responder: Option<Arc<dyn Fn(StatusCode) + Send + Sync>>,
}

const LIMITE_POR_DEFECTO: usize = 2 * 1024 * 1024;
const MAX_CABECERA: usize = 64 * 1024;
/// Una conexión sin pedidos se cierra pasado esto.
const OCIOSA: Duration = Duration::from_secs(120);

impl<S: Clone + Send + Sync + 'static> App<S> {
    /// El tope de cada pedido: pasado, se contesta 408 y se cierra la
    /// conexión (lo que el handler estuviera haciendo termina solo).
    pub fn tope(mut self, tope: Duration) -> Self {
        self.tope = tope;
        self
    }

    /// Se llama con el código de cada respuesta.
    pub fn al_responder(mut self, f: impl Fn(StatusCode) + Send + Sync + 'static) -> Self {
        self.al_responder = Some(Arc::new(f));
        self
    }

    /// La ruta y el parámetro, si hay.
    fn buscar(&self, ruta: &str) -> Option<(usize, Option<String>)> {
        let limpia = ruta.trim_end_matches('/');
        let limpia = if limpia.is_empty() { "/" } else { limpia };
        if let Some(&i) = self.fijas.get(limpia) {
            return Some((i, None));
        }
        let partes: Vec<&str> = ruta.split('/').filter(|s| !s.is_empty()).collect();
        'rutas: for &i in &self.con_parametro {
            let r = &self.rutas[i];
            if r.segmentos.len() != partes.len() {
                continue;
            }
            let mut parametro = None;
            for (seg, parte) in r.segmentos.iter().zip(&partes) {
                match seg {
                    Some(s) if s != parte => continue 'rutas,
                    Some(_) => {}
                    None => parametro = Some((*parte).to_string()),
                }
            }
            return Some((i, parametro));
        }
        None
    }

    /// Atiende un pedido ya leído.
    fn manejar(&self, mut pedido: Request, ruta: Option<(usize, Option<String>)>) -> Response {
        match ruta {
            None => StatusCode::NOT_FOUND.into_response(),
            Some((i, parametro)) => {
                let r = &self.rutas[i];
                pedido.parametro = parametro;
                match r.metodos.metodos.iter().find(|(m, _)| *m == pedido.metodo) {
                    None => StatusCode::METHOD_NOT_ALLOWED.into_response(),
                    Some((_, h)) => match r.guardia.as_ref().map(|g| g(&pedido)) {
                        Some(Err(r)) => r,
                        // Un pánico es un error de este pedido, no del hilo.
                        _ => crate::util::background::protegido(|| h(pedido, self.estado.clone()))
                            .unwrap_or_else(|e| {
                                crate::error!(error = %e, "un handler entró en pánico");
                                StatusCode::INTERNAL_SERVER_ERROR.into_response()
                            }),
                    },
                }
            }
        }
    }

    /// Para los tests: un pedido sin pasar por la red.
    pub fn probar(
        &self,
        metodo: &str,
        objetivo: &str,
        cabeceras: &[(&str, &str)],
        cuerpo: &[u8],
    ) -> Response {
        let (ruta, consulta) = objetivo.split_once('?').unwrap_or((objetivo, ""));
        let pedido = Request {
            metodo: metodo.to_string(),
            ruta: ruta.to_string(),
            consulta: consulta.to_string(),
            cabeceras: cabeceras
                .iter()
                .map(|(n, v)| (n.to_ascii_lowercase(), v.to_string()))
                .collect(),
            cuerpo: cuerpo.to_vec(),
            parametro: None,
        };
        let r = self.buscar(&pedido.ruta);
        self.manejar(pedido, r)
    }
}

// ── La conexión ──────────────────────────────────────────────────────────────

/// Cuántas conexiones a la vez. El bot usa menos de 20; esto es para que un
/// error en otro programa no llene la máquina de hilos.
const MAX_CONEXIONES: usize = 256;

/// Una conexión, vista por quien vigila el tope.
struct Conexion {
    sock: TcpStream,
    /// Hasta cuándo puede tardar el pedido en curso. El que lo saca —el hilo de
    /// la conexión al terminar, o el vigía al vencerse— es el que contesta.
    limite: Mutex<Option<Instant>>,
}

impl Conexion {
    fn tomar(&self) -> Option<Instant> {
        self.limite.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

type Conexiones = Arc<Mutex<Vec<Weak<Conexion>>>>;

/// Contesta 408 y corta los pedidos que pasaron su tope. Termina cuando la app
/// se suelta.
fn vigilar<S>(app: &Weak<App<S>>, todas: &Conexiones, tope: Duration) {
    let cada = (tope / 8).clamp(Duration::from_millis(5), Duration::from_secs(1));
    while app.strong_count() > 0 {
        std::thread::sleep(cada);
        let vivas: Vec<_> = {
            let mut t = todas.lock().unwrap_or_else(|e| e.into_inner());
            t.retain(|c| c.strong_count() > 0);
            t.iter().filter_map(Weak::upgrade).collect()
        };
        let ahora = Instant::now();
        for c in vivas {
            let vencido = {
                let mut l = c.limite.lock().unwrap_or_else(|e| e.into_inner());
                l.take_if(|l| *l <= ahora).is_some()
            };
            if vencido {
                if let Some(f) = app.upgrade().and_then(|a| a.al_responder.clone()) {
                    f(StatusCode::REQUEST_TIMEOUT);
                }
                let r = StatusCode::REQUEST_TIMEOUT.into_response();
                let _ = escribir(&c.sock, &r, true);
                let _ = c.sock.shutdown(Shutdown::Both);
            }
        }
    }
}

/// Sirve para siempre, en el hilo que llama.
pub fn serve<S: Clone + Send + Sync + 'static>(escucha: TcpListener, app: App<S>) -> ! {
    let app = Arc::new(app);
    let todas: Conexiones = Arc::default();
    let cuantas = Arc::new(AtomicUsize::new(0));
    {
        let (app, todas, tope) = (Arc::downgrade(&app), todas.clone(), app.tope);
        std::thread::spawn(move || vigilar(&app, &todas, tope));
    }
    loop {
        // Sin descriptores libres, por ejemplo: esperar un poco y seguir.
        let Ok((sock, _)) = escucha.accept() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        /// Descuenta la conexión aunque su hilo falle.
        struct Cuenta(Arc<AtomicUsize>);
        impl Drop for Cuenta {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        cuantas.fetch_add(1, Ordering::Relaxed);
        let cuenta = Cuenta(cuantas.clone());
        if cuantas.load(Ordering::Relaxed) > MAX_CONEXIONES {
            let _ = escribir(
                &sock,
                &StatusCode::SERVICE_UNAVAILABLE.into_response(),
                true,
            );
            continue;
        }
        let (app, todas) = (app.clone(), todas.clone());
        let hilo = std::thread::Builder::new().name("conexion".into());
        // Si no se puede crear, la conexión se cierra y el bot reintenta.
        let _ = hilo.spawn(move || {
            let _cuenta = cuenta;
            let c = Arc::new(Conexion {
                sock,
                limite: Mutex::new(None),
            });
            todas
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Arc::downgrade(&c));
            atender(&c, &app);
        });
    }
}

fn buscar_fin(buf: &[u8], aguja: &[u8]) -> Option<usize> {
    buf.windows(aguja.len()).position(|w| w == aguja)
}

/// Lee más bytes, hasta tener `hasta` si se sabe cuántos hacen falta; `false`
/// si la conexión se cerró o pasó el tiempo.
fn leer_mas(mut sock: &TcpStream, buf: &mut Vec<u8>, hasta: usize) -> bool {
    let n = buf.len();
    if hasta > n {
        let mut resto = sock.take((hasta - n) as u64);
        return resto.read_to_end(buf).is_ok() && buf.len() == hasta;
    }
    buf.resize(n + 8 * 1024, 0);
    let leidos = sock.read(&mut buf[n..]).unwrap_or(0);
    buf.truncate(n + leidos);
    leidos > 0
}

fn escribir(mut sock: &TcpStream, r: &Response, cerrar: bool) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let mut cabeza = String::with_capacity(128);
    let _ = write!(
        cabeza,
        "HTTP/1.1 {} {}\r\n",
        r.estado.as_u16(),
        r.estado.motivo()
    );
    for (n, v) in &r.cabeceras {
        let _ = write!(cabeza, "{n}: {v}\r\n");
    }
    let _ = write!(cabeza, "content-length: {}\r\n", r.cuerpo.len());
    if cerrar {
        cabeza.push_str("connection: close\r\n");
    }
    cabeza.push_str("\r\n");
    if r.cuerpo.len() <= 16 * 1024 {
        // Una sola escritura: con TCP_NODELAY, dos serían dos paquetes.
        let mut todo = cabeza.into_bytes();
        todo.extend_from_slice(&r.cuerpo);
        sock.write_all(&todo)
    } else {
        sock.write_all(cabeza.as_bytes())?;
        sock.write_all(&r.cuerpo)
    }
}

/// Saca el cuerpo en trozos de `buf` (desde el principio), leyendo lo que
/// falte. `Err` con la respuesta si se pasa del límite o viene mal.
fn leer_trozos(
    sock: &TcpStream,
    buf: &mut Vec<u8>,
    limite: usize,
) -> Result<Vec<u8>, Option<Response>> {
    let mut cuerpo = Vec::new();
    let mut pos = 0;
    loop {
        let fin_linea = loop {
            if let Some(i) = buscar_fin(&buf[pos..], b"\r\n") {
                break pos + i;
            }
            if buf.len() - pos > 1024 || !leer_mas(sock, buf, 0) {
                return Err(None);
            }
        };
        let linea = std::str::from_utf8(&buf[pos..fin_linea]).map_err(|_| None)?;
        let tam = usize::from_str_radix(linea.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| None)?;
        pos = fin_linea + 2;
        if tam == 0 {
            // Sin trailers: el pedido termina en la línea vacía.
            while buscar_fin(&buf[pos..], b"\r\n").is_none() {
                if !leer_mas(sock, buf, 0) {
                    return Err(None);
                }
            }
            let fin = pos + buscar_fin(&buf[pos..], b"\r\n").unwrap_or(0) + 2;
            buf.drain(..fin);
            return Ok(cuerpo);
        }
        if cuerpo.len() + tam > limite {
            return Err(Some(rechazo(
                StatusCode::PAYLOAD_TOO_LARGE,
                "length limit exceeded".into(),
            )));
        }
        if buf.len() < pos + tam + 2 && !leer_mas(sock, buf, pos + tam + 2) {
            return Err(None);
        }
        cuerpo.extend_from_slice(&buf[pos..pos + tam]);
        pos += tam + 2;
    }
}

fn atender<S: Clone + Send + Sync + 'static>(con: &Conexion, app: &App<S>) {
    let mut sock = &con.sock;
    let _ = sock.set_nodelay(true);
    let _ = sock.set_read_timeout(Some(OCIOSA));
    let _ = sock.set_write_timeout(Some(OCIOSA));
    let mut buf: Vec<u8> = Vec::with_capacity(16 * 1024);
    loop {
        // La cabecera.
        let fin = loop {
            if let Some(i) = buscar_fin(&buf, b"\r\n\r\n") {
                break i;
            }
            if buf.len() > MAX_CABECERA {
                let r = StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE.into_response();
                let _ = escribir(sock, &r, true);
                return;
            }
            if !leer_mas(sock, &mut buf, 0) {
                return;
            }
        };
        let Ok(cabeza) = std::str::from_utf8(&buf[..fin]) else {
            let _ = escribir(sock, &StatusCode::BAD_REQUEST.into_response(), true);
            return;
        };
        let mut lineas = cabeza.split("\r\n");
        let mut primera = lineas.next().unwrap_or("").split(' ');
        let (metodo, objetivo, version) = (
            primera.next().unwrap_or("").to_string(),
            primera.next().unwrap_or("").to_string(),
            primera.next().unwrap_or(""),
        );
        if metodo.is_empty() || !objetivo.starts_with('/') || !version.starts_with("HTTP/1.") {
            let _ = escribir(sock, &StatusCode::BAD_REQUEST.into_response(), true);
            return;
        }
        let http10 = version == "HTTP/1.0";
        let cabeceras: Vec<(String, String)> = lineas
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
            .collect();
        buf.drain(..fin + 4);

        let valor = |n: &str| {
            cabeceras
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, v)| v.as_str())
        };
        let conexion = valor("connection").unwrap_or("").to_ascii_lowercase();
        let cerrar = conexion.contains("close") || (http10 && !conexion.contains("keep-alive"));
        let en_trozos =
            valor("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let largo = match valor("content-length").map(|v| v.parse::<usize>()) {
            None => 0,
            Some(Ok(n)) => n,
            Some(Err(_)) => {
                let _ = escribir(sock, &StatusCode::BAD_REQUEST.into_response(), true);
                return;
            }
        };
        let espera_continuar =
            valor("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue"));

        let (ruta, consulta) = objetivo.split_once('?').unwrap_or((&objetivo, ""));
        let (ruta, consulta) = (ruta.to_string(), consulta.to_string());
        let encontrada = app.buscar(&ruta);
        let limite = encontrada
            .as_ref()
            .and_then(|(i, _)| app.rutas[*i].metodos.limite)
            .unwrap_or(LIMITE_POR_DEFECTO);

        // El cuerpo.
        if largo > limite {
            let r = rechazo(
                StatusCode::PAYLOAD_TOO_LARGE,
                "length limit exceeded".into(),
            );
            if let Some(f) = &app.al_responder {
                f(r.status());
            }
            let _ = escribir(sock, &r, true);
            return;
        }
        if espera_continuar
            && (largo > 0 || en_trozos)
            && sock.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err()
        {
            return;
        }
        let cuerpo = if en_trozos {
            match leer_trozos(sock, &mut buf, limite) {
                Ok(c) => c,
                Err(r) => {
                    let r = r.unwrap_or_else(|| StatusCode::BAD_REQUEST.into_response());
                    let _ = escribir(sock, &r, true);
                    return;
                }
            }
        } else {
            if buf.len() < largo && !leer_mas(sock, &mut buf, largo) {
                return;
            }
            let resto = buf.split_off(largo);
            std::mem::replace(&mut buf, resto)
        };

        let pedido = Request {
            metodo,
            ruta,
            consulta,
            cabeceras,
            cuerpo,
            parametro: None,
        };
        let limite = Instant::now() + app.tope;
        *con.limite.lock().unwrap_or_else(|e| e.into_inner()) = Some(limite);
        let respuesta = app.manejar(pedido, encontrada);
        // Si el vigía ya contestó el 408, esta conexión está cerrada.
        if con.tomar().is_none() {
            return;
        }
        if let Some(f) = &app.al_responder {
            f(respuesta.status());
        }
        if escribir(sock, &respuesta, cerrar).is_err() || cerrar {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    /// Lee una respuesta entera (la cabecera y `content-length` bytes).
    fn leer(s: &mut TcpStream) -> String {
        let mut b = Vec::new();
        loop {
            let mut t = [0u8; 4096];
            let n = s.read(&mut t).unwrap();
            b.extend_from_slice(&t[..n]);
            if let Some(i) = buscar_fin(&b, b"\r\n\r\n") {
                let cab = String::from_utf8_lossy(&b[..i]).to_ascii_lowercase();
                let largo: usize = cab
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .map_or(0, |v| v.parse().unwrap());
                if b.len() >= i + 4 + largo {
                    return String::from_utf8_lossy(&b).into_owned();
                }
            }
            if n == 0 {
                return String::from_utf8_lossy(&b).into_owned();
            }
        }
    }

    #[derive(Deserialize)]
    struct Q {
        n: u32,
        texto: Option<String>,
        activo: Option<bool>,
        formato: Option<Formato>,
    }

    #[derive(Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "lowercase")]
    enum Formato {
        Png,
        Webp,
    }

    #[derive(Deserialize, Serialize)]
    struct Cuerpo {
        a: i32,
    }

    fn suma(State(base): State<i32>, Json(c): Json<Cuerpo>) -> Json<serde_json::Value> {
        Json(serde_json::json!({ "total": base + c.a }))
    }

    fn consulta(Query(q): Query<Q>) -> (StatusCode, String) {
        (
            StatusCode::OK,
            format!("{}|{:?}|{:?}|{:?}", q.n, q.texto, q.activo, q.formato),
        )
    }

    fn uno(Path(id): Path<String>) -> String {
        format!("id={id}")
    }

    fn crudo(cuerpo: Bytes) -> ([(&'static str, &'static str); 1], Vec<u8>) {
        ([(http::header::CONTENT_TYPE, "image/webp")], cuerpo.0)
    }

    fn opcional(c: Option<Json<Cuerpo>>) -> String {
        format!("{}", c.map_or(-1, |Json(c)| c.a))
    }

    fn lento() -> StatusCode {
        std::thread::sleep(Duration::from_secs(2));
        StatusCode::OK
    }

    fn app() -> App<i32> {
        let publicas = Router::new().route("/libre", get(|| "libre"));
        let protegidas = Router::new()
            .route("/suma", post(suma))
            .route("/consulta", get(consulta))
            .route("/cosa/:id", get(uno).delete(uno))
            .route("/cosa/:id/extra", post(uno))
            .route("/crudo", post(crudo).layer(DefaultBodyLimit::max(8)))
            .route("/opcional", post(opcional))
            .route("/lento", get(lento))
            .proteger(Arc::new(|p: &Request| match p.headers().get("x-api-key") {
                Some("clave") => Ok(()),
                _ => Err((StatusCode::UNAUTHORIZED, "no").into_response()),
            }));
        Router::new()
            .merge(publicas)
            .merge(protegidas)
            .with_state(10)
            .tope(Duration::from_millis(100))
    }

    const K: (&str, &str) = ("X-Api-Key", "clave");

    #[test]
    fn extractores_y_respuestas() {
        let a = app();
        let r = a.probar("POST", "/suma", &[K], br#"{"a":5}"#);
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.cabecera("content-type"), Some("application/json"));
        assert_eq!(r.cuerpo(), br#"{"total":15}"#);

        let r = a.probar(
            "GET",
            "/consulta?n=7&texto=hola+mundo%21&activo=true&formato=webp",
            &[K],
            b"",
        );
        assert_eq!(
            std::str::from_utf8(r.cuerpo()).unwrap(),
            r#"7|Some("hola mundo!")|Some(true)|Some(Webp)"#
        );
        let r = a.probar("GET", "/consulta?n=x", &[K], b"");
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = a.probar("GET", "/consulta?n=1&formato=gif", &[K], b"");
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);

        let r = a.probar("GET", "/cosa/51999%40s.whatsapp.net", &[K], b"");
        assert_eq!(r.cuerpo(), b"id=51999@s.whatsapp.net");
        let r = a.probar("DELETE", "/cosa/abc/", &[K], b"");
        assert_eq!(r.cuerpo(), b"id=abc");
        let r = a.probar("POST", "/cosa/abc/extra", &[K], b"");
        assert_eq!(r.cuerpo(), b"id=abc");

        let r = a.probar("POST", "/crudo", &[K], b"RIFF");
        assert_eq!(
            (r.cabecera("content-type"), r.cuerpo()),
            (Some("image/webp"), &b"RIFF"[..])
        );

        assert_eq!(a.probar("POST", "/opcional", &[K], b"").cuerpo(), b"-1");
        assert_eq!(
            a.probar("POST", "/opcional", &[K], br#"{"a":3}"#).cuerpo(),
            b"3"
        );
    }

    #[test]
    fn errores_como_axum() {
        let a = app();
        assert_eq!(
            a.probar("POST", "/suma", &[K], b"{no es json").status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            a.probar("POST", "/suma", &[K], br#"{"a":"x"}"#).status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            a.probar("GET", "/no-existe", &[K], b"").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            a.probar("GET", "/suma", &[K], b"").status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    #[test]
    fn la_guardia_solo_en_las_protegidas() {
        let a = app();
        assert_eq!(a.probar("GET", "/libre", &[], b"").cuerpo(), b"libre");
        assert_eq!(
            a.probar("POST", "/suma", &[], br#"{"a":1}"#).status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            a.probar("POST", "/suma", &[("x-api-key", "otra")], br#"{"a":1}"#)
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn decodifica_la_url() {
        assert_eq!(decodificar("a%20b+c", true), "a b c");
        assert_eq!(decodificar("a%20b+c", false), "a b+c");
        assert_eq!(decodificar("100%", true), "100%");
        assert_eq!(decodificar("%zz%4", true), "%zz%4");
        assert_eq!(decodificar("%C3%B1", true), "ñ");
    }

    /// Por la red: keep-alive, trozos, 100-continue, el límite y el cierre.
    #[test]
    fn por_tcp() {
        let escucha = TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = escucha.local_addr().unwrap();
        std::thread::spawn(move || serve(escucha, app()));
        let mut s = TcpStream::connect(dir).unwrap();

        // Dos pedidos por la misma conexión, el segundo en trozos.
        s.write_all(b"POST /suma HTTP/1.1\r\nHost: x\r\nX-Api-Key: clave\r\nContent-Length: 7\r\n\r\n{\"a\":1}").unwrap();
        let r = leer(&mut s);
        assert!(
            r.starts_with("HTTP/1.1 200 OK\r\n") && r.ends_with(r#"{"total":11}"#),
            "{r}"
        );
        s.write_all(b"POST /suma HTTP/1.1\r\nx-api-key: clave\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":2}\r\n0\r\n\r\n")
            .unwrap();
        let r = leer(&mut s);
        assert!(r.ends_with(r#"{"total":12}"#), "{r}");

        // 100-continue.
        s.write_all(b"POST /crudo HTTP/1.1\r\nx-api-key: clave\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n").unwrap();
        let r = leer(&mut s);
        assert!(r.starts_with("HTTP/1.1 100 Continue"), "{r}");
        s.write_all(b"RIFF").unwrap();
        let r = leer(&mut s);
        assert!(
            r.contains("content-type: image/webp") && r.ends_with("RIFF"),
            "{r}"
        );

        // Pasado el límite de la ruta: 413 y se cierra.
        s.write_all(
            b"POST /crudo HTTP/1.1\r\nx-api-key: clave\r\nContent-Length: 9\r\n\r\n123456789",
        )
        .unwrap();
        let r = leer(&mut s);
        assert!(
            r.starts_with("HTTP/1.1 413") && r.contains("connection: close"),
            "{r}"
        );
        let mut t = [0u8; 1];
        assert_eq!(s.read(&mut t).unwrap(), 0);

        // Colgado: 408 del vigía, y se cierra.
        let mut s = TcpStream::connect(dir).unwrap();
        s.write_all(b"GET /lento HTTP/1.1\r\nx-api-key: clave\r\n\r\n")
            .unwrap();
        let t0 = Instant::now();
        let r = leer(&mut s);
        assert!(r.starts_with("HTTP/1.1 408"), "{r}");
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert_eq!(s.read(&mut t).unwrap_or(0), 0);

        // Basura: 400 y se cierra.
        let mut s = TcpStream::connect(dir).unwrap();
        s.write_all(b"hola\r\n\r\n").unwrap();
        assert!(leer(&mut s).starts_with("HTTP/1.1 400"));
    }
}
