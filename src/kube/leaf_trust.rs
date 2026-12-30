//! Trust a server certificate listed as the kubeconfig's CA, the way `kubectl`
//! does, but only after kube's own client has failed with `UnknownIssuer`.
//!
//! Neither kube nor rustls supports this (webpki deliberately anchors only on
//! issuers), so flux9s keeps it. If either ever does, this module can go:
//! <https://github.com/dgunzy/flux9s/issues/363> watches for that.
//!
//! Some kubeconfigs carry the API server's own certificate in
//! `certificate-authority-data` instead of the CA that issued it. Go trusts a
//! server certificate that exactly matches one in the CA pool, so `kubectl` and
//! `flux` connect; rustls only anchors on CAs, so kube fails with
//! `UnknownIssuer`.
//!
//! How narrow this is:
//! - [`LeafTrustLayer::for_config`] installs nothing unless the kubeconfig's CA
//!   list contains a server certificate. Every other setup (with or without a
//!   proxy) gets kube's client exactly as before.
//! - Where it is installed, every request still goes through kube's client
//!   first. Only a request that fails with `UnknownIssuer` is retried through a
//!   second client whose verifier also accepts the listed certificate itself;
//!   once that works, later requests go straight to it.
//! - That verifier is the one proposed in kube-rs/kube#2192: normal verification against
//!   the kubeconfig's certificates first, and on `UnknownIssuer` it accepts the
//!   server's certificate only if it is byte-for-byte one of them and names the
//!   server.

use std::error::Error as StdError;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};

use base64::Engine as _;
use http::{HeaderValue, Request, Response, Uri};
use http_body_util::BodyExt;
use hyper_util::client::legacy::connect::proxy::{SocksV5, Tunnel};
use hyper_util::client::legacy::connect::{Connection, HttpConnector};
use hyper_util::rt::TokioExecutor;
use kube::client::{Body, ConfigExt, DynBody};
use kube::{Client, Config};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tower::{BoxError, Layer, Service, ServiceBuilder};

use super::tls::is_issued_server_certificate;

/// Wraps kube's client stack with the `UnknownIssuer` fallback (module docs).
#[derive(Clone)]
pub struct LeafTrustLayer {
    shared: Arc<Shared>,
}

struct Shared {
    /// The config as the kubeconfig gave it, before `tls::prepare` dropped
    /// the server certificate from its CA list.
    config: Config,
    /// Built on first need; `None` if it couldn't be.
    fallback: OnceLock<Option<Client>>,
    /// The fallback has connected: send everything to it.
    switched: AtomicBool,
}

impl LeafTrustLayer {
    /// The layer for `config`, or `None` (leave kube's client alone) unless
    /// its CA list has a server certificate in it and neither an in-cluster CA
    /// file nor `insecure-skip-tls-verify` is in play.
    pub fn for_config(config: &Config) -> Option<Self> {
        let roots = config.root_cert.as_ref()?;
        if config.root_cert_file.is_some()
            || config.accept_invalid_certs
            || !roots.iter().any(|der| is_issued_server_certificate(der))
        {
            return None;
        }
        Some(Self {
            shared: Arc::new(Shared {
                config: config.clone(),
                fallback: OnceLock::new(),
                switched: AtomicBool::new(false),
            }),
        })
    }
}

impl Shared {
    fn fallback(&self) -> Option<Client> {
        self.fallback
            .get_or_init(|| match fallback_client(&self.config) {
                Ok(client) => Some(client),
                Err(e) => {
                    tracing::warn!(
                        "Could not build the certificate-authority fallback client: {e}"
                    );
                    None
                }
            })
            .clone()
    }
}

impl<S> Layer<S> for LeafTrustLayer {
    type Service = LeafTrust<S>;

    fn layer(&self, inner: S) -> Self::Service {
        LeafTrust {
            inner,
            shared: self.shared.clone(),
        }
    }
}

/// See [`LeafTrustLayer`].
pub struct LeafTrust<S> {
    inner: S,
    shared: Arc<Shared>,
}

type BoxResponse = Response<Box<DynBody>>;

impl<S> Service<Request<Body>> for LeafTrust<S>
where
    S: Service<Request<Body>, Response = BoxResponse, Error = BoxError>,
    S::Future: Send + 'static,
{
    type Response = BoxResponse;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<BoxResponse, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request<Body>) -> Self::Future {
        if self.shared.switched.load(Ordering::Relaxed)
            && let Some(fallback) = self.shared.fallback()
        {
            return Box::pin(send(fallback, request));
        }
        let retry = try_clone(&request);
        let first = self.inner.call(request);
        let shared = self.shared.clone();
        Box::pin(async move {
            let error = match first.await {
                Err(error) if is_unknown_issuer(error.as_ref()) => error,
                other => return other,
            };
            let (Some(retry), Some(fallback)) = (retry, shared.fallback()) else {
                return Err(error);
            };
            match send(fallback, retry).await {
                Ok(response) => {
                    if !shared.switched.swap(true, Ordering::Relaxed) {
                        tracing::warn!(
                            "{}: the server's certificate is listed in the kubeconfig's certificate-authority; \
                             trusting it as kubectl does (see https://github.com/dgunzy/flux9s/issues/363)",
                            shared.config.cluster_url
                        );
                    }
                    Ok(response)
                }
                Err(fallback_error) => {
                    tracing::debug!("Certificate-authority fallback failed too: {fallback_error}");
                    Err(error)
                }
            }
        })
    }
}

async fn send(client: Client, request: Request<Body>) -> Result<BoxResponse, BoxError> {
    let response = client.send(request).await?;
    Ok(response.map(|body| Box::new(body.map_err(BoxError::from)) as Box<DynBody>))
}

/// A copy to retry with. Requests built by kube carry their whole body, so
/// this is `None` only for a streamed body (which can't be resent).
fn try_clone(request: &Request<Body>) -> Option<Request<Body>> {
    let mut copy = Request::new(request.body().try_clone()?);
    *copy.method_mut() = request.method().clone();
    *copy.uri_mut() = request.uri().clone();
    *copy.version_mut() = request.version();
    *copy.headers_mut() = request.headers().clone();
    // kube names its requests with this extension (the tracing span name).
    if let Some(name) = request.extensions().get::<&'static str>() {
        copy.extensions_mut().insert(*name);
    }
    Some(copy)
}

/// Whether `error`, or anything it wraps, is rustls rejecting the server's
/// certificate as signed by no trusted CA. `io::Error` hides what it wraps
/// from `source()`, so it is opened explicitly.
fn is_unknown_issuer(error: &(dyn StdError + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if matches!(
            error.downcast_ref::<rustls::Error>(),
            Some(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer
            ))
        ) {
            return true;
        }
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && let Some(inner) = io.get_ref()
            && is_unknown_issuer(inner)
        {
            return true;
        }
        next = error.source();
    }
    false
}

/// kube's client stack with [`KubeconfigCertVerifier`] in place of kube's
/// verifier. The proxy is reached the way kube reaches it (`http://` and
/// `https://` through CONNECT with the URL's basic auth, `socks5://`);
/// client certificates, auth, extra headers, timeouts and `tls-server-name`
/// are kept. Left out: retries, gzip and request tracing.
fn fallback_client(config: &Config) -> Result<Client, BoxError> {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    let Some(proxy) = config.proxy_url.as_ref() else {
        return client_over(config, http);
    };
    match proxy.scheme_str() {
        Some("socks5" | "socks5h") => client_over(config, SocksV5::new(proxy.clone(), http)),
        Some("http") => client_over(
            config,
            with_proxy_auth(proxy, Tunnel::new(proxy.clone(), http)),
        ),
        Some("https") => {
            // The proxy itself is verified by kube's normal rules.
            let to_proxy = config.rustls_https_connector_with_connector(http)?;
            client_over(
                config,
                with_proxy_auth(proxy, Tunnel::new(proxy.clone(), to_proxy)),
            )
        }
        _ => Err(format!("unsupported proxy URL {proxy}").into()),
    }
}

/// `Proxy-Authorization` from the proxy URL's `user:password@`, as kube sends it.
fn with_proxy_auth<C>(proxy: &Uri, tunnel: Tunnel<C>) -> Tunnel<C> {
    let Some((userinfo, _)) = proxy.authority().and_then(|a| a.as_str().split_once('@')) else {
        return tunnel;
    };
    let decoded: Vec<u8> = percent_encoding::percent_decode_str(userinfo).collect();
    let value = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(decoded)
    );
    match HeaderValue::from_str(&value) {
        Ok(header) => tunnel.with_auth(header),
        Err(_) => tunnel,
    }
}

/// The client over `transport` (a direct or proxied TCP connection).
fn client_over<H>(config: &Config, transport: H) -> Result<Client, BoxError>
where
    H: Service<Uri> + Clone + Send + Sync + 'static,
    H::Response: Connection + hyper::rt::Read + hyper::rt::Write + Send + Unpin + 'static,
    H::Future: Send + 'static,
    H::Error: Into<BoxError>,
{
    let roots = config.root_cert.as_deref().unwrap_or_default();
    let mut tls = config.rustls_client_config()?;
    let verifier = KubeconfigCertVerifier::new(roots, tls.crypto_provider().clone())?;
    tls.dangerous().set_certificate_verifier(Arc::new(verifier));

    let mut https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls)
        .https_or_http();
    if let Some(name) = &config.tls_server_name {
        https = https.with_server_name_resolver(hyper_rustls::FixedServerNameResolver::new(
            ServerName::try_from(name.clone())?,
        ));
    }
    let mut connector =
        hyper_timeout::TimeoutConnector::new(https.enable_http1().wrap_connector(transport));
    connector.set_connect_timeout(config.connect_timeout);
    connector.set_read_timeout(config.read_timeout);
    connector.set_write_timeout(config.write_timeout);
    connector.set_reset_reader_on_write(config.reset_reader_on_write);
    let http_client: hyper_util::client::legacy::Client<_, Body> =
        hyper_util::client::legacy::Builder::new(TokioExecutor::new()).build(connector);

    let service = ServiceBuilder::new()
        .layer(config.base_uri_layer())
        .option_layer(config.auth_layer()?)
        .layer(config.extra_headers_layer()?)
        .map_err(BoxError::from)
        .service(http_client);
    Ok(Client::new(service, config.default_namespace.clone()))
}

/// Verifies against the kubeconfig's certificates like rustls does, and on
/// `UnknownIssuer` also accepts a server certificate that is one of them
/// exactly (and names the server). Expiry and server-auth usage were already
/// checked by then: webpki reports those ahead of `UnknownIssuer`.
#[derive(Debug)]
struct KubeconfigCertVerifier {
    webpki: Arc<WebPkiServerVerifier>,
    certs: Vec<CertificateDer<'static>>,
}

impl KubeconfigCertVerifier {
    fn new(roots: &[Vec<u8>], provider: Arc<CryptoProvider>) -> Result<Self, BoxError> {
        let certs: Vec<CertificateDer<'static>> =
            roots.iter().cloned().map(CertificateDer::from).collect();
        let mut store = RootCertStore::empty();
        store.add_parsable_certificates(certs.iter().cloned());
        let webpki =
            WebPkiServerVerifier::builder_with_provider(Arc::new(store), provider).build()?;
        Ok(Self { webpki, certs })
    }
}

impl ServerCertVerifier for KubeconfigCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.webpki.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Err(rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer))
                if self
                    .certs
                    .iter()
                    .any(|cert| cert.as_ref() == end_entity.as_ref()) =>
            {
                rustls::client::verify_server_name(
                    &ParsedCertificate::try_from(end_entity)?,
                    server_name,
                )?;
                Ok(ServerCertVerified::assertion())
            }
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::tls;
    use rustls::pki_types::PrivateKeyDer;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    struct Fixtures {
        ca: Vec<u8>,
        server: Vec<u8>,
        sibling: Vec<u8>,
        server_key: Vec<u8>,
    }

    /// A CA and two server certificates it issued for 127.0.0.1/localhost,
    /// generated once per test run (no keys in the repo). Valid from 2019:
    /// macOS rejects server certificates issued later than mid-2019 with
    /// long validity before it gets as far as `UnknownIssuer`.
    fn fixtures() -> &'static Fixtures {
        use rcgen::{
            BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose,
            IsCa, KeyPair, KeyUsagePurpose, date_time_ymd,
        };
        static FIXTURES: std::sync::OnceLock<Fixtures> = std::sync::OnceLock::new();
        FIXTURES.get_or_init(|| {
            let dated = |mut params: CertificateParams, name: &str| {
                params.distinguished_name.push(DnType::CommonName, name);
                params.not_before = date_time_ymd(2019, 1, 1);
                params.not_after = date_time_ymd(2119, 1, 1);
                params
            };
            let mut ca = dated(CertificateParams::default(), "leaf-trust test CA");
            ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
            let ca = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();

            let server_cert = |name: &str| {
                let mut params = dated(
                    CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()]).unwrap(),
                    name,
                );
                params.is_ca = IsCa::ExplicitNoCa;
                params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
                params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
                let key = KeyPair::generate().unwrap();
                let cert = params.signed_by(&key, &ca).unwrap();
                (cert.der().to_vec(), key.serialize_der())
            };
            let (server, server_key) = server_cert("server");
            let (sibling, _) = server_cert("sibling");
            Fixtures {
                ca: ca.der().to_vec(),
                server,
                sibling,
                server_key,
            }
        })
    }

    fn der(name: &str) -> Vec<u8> {
        let fixtures = fixtures();
        match name {
            "ca" => fixtures.ca.clone(),
            "server" => fixtures.server.clone(),
            "sibling" => fixtures.sibling.clone(),
            "server-key" => fixtures.server_key.clone(),
            _ => unreachable!("unknown fixture {name}"),
        }
    }

    const VERSION: &str = r#"{"major":"1","minor":"33","gitVersion":"v1.33.0","gitCommit":"x","gitTreeState":"clean","buildDate":"2025-01-01T00:00:00Z","goVersion":"go1.24","compiler":"gc","platform":"linux/arm64"}"#;

    /// An API server on 127.0.0.1 presenting only the server certificate (no chain),
    /// answering every request with `/version`. Returns its URL.
    fn api_server() -> String {
        // The same provider kube picks for the client side.
        let provider = Config::new("https://127.0.0.1".parse().unwrap())
            .rustls_client_config()
            .unwrap()
            .crypto_provider()
            .clone();
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![der("server").into()],
                    PrivateKeyDer::Pkcs8(der("server-key").into()),
                )
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let config = config.clone();
                std::thread::spawn(move || {
                    let connection = rustls::ServerConnection::new(config).unwrap();
                    let mut tls = rustls::StreamOwned::new(connection, stream);
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        // A rejected handshake ends here.
                        if tls.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let _ = write!(
                        tls,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{VERSION}",
                        VERSION.len()
                    );
                    let _ = tls.flush();
                });
            }
        });
        url
    }

    /// An HTTP CONNECT proxy on 127.0.0.1 that requires `user:p@ss` and
    /// counts the tunnels it opened. Returns its URL and that count.
    fn connect_proxy() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://user:p%40ss@{}", listener.local_addr().unwrap());
        let tunnels = Arc::new(AtomicUsize::new(0));
        let count = tunnels.clone();
        std::thread::spawn(move || {
            for mut client in listener.incoming().flatten() {
                let count = count.clone();
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if client.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_lowercase();
                    // base64("user:p@ss")
                    if !head.contains("proxy-authorization: basic dxnlcjpwqhnz") {
                        let _ =
                            client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n");
                        return;
                    }
                    let target = head.split_whitespace().nth(1).unwrap().to_string();
                    let upstream = TcpStream::connect(target).unwrap();
                    client
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .unwrap();
                    count.fetch_add(1, Ordering::SeqCst);
                    let (mut up_read, mut client_write) =
                        (upstream.try_clone().unwrap(), client.try_clone().unwrap());
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut up_read, &mut client_write);
                    });
                    let (mut client_read, mut up_write) = (client, upstream);
                    let _ = std::io::copy(&mut client_read, &mut up_write);
                });
            }
        });
        (url, tunnels)
    }

    fn config(url: &str, roots: &[&str]) -> Config {
        let mut config = Config::new(url.parse().unwrap());
        config.root_cert = Some(roots.iter().map(|name| der(name)).collect());
        config
    }

    /// The hive02 shape: the server's own certificate as the only "CA".
    #[tokio::test]
    async fn the_servers_own_certificate_as_the_ca_connects_like_kubectl() {
        let url = api_server();
        let client = tls::client(config(&url, &["server"])).unwrap();
        // Twice: the first switches to the fallback, the second goes straight to it.
        for _ in 0..2 {
            assert_eq!(client.apiserver_version().await.unwrap().minor, "33");
        }
    }

    /// The same, behind an authenticating HTTP proxy (`HTTPS_PROXY`).
    #[tokio::test]
    async fn the_servers_own_certificate_as_the_ca_connects_through_a_proxy() {
        let url = api_server();
        let (proxy, tunnels) = connect_proxy();
        let mut config = config(&url, &["server"]);
        config.proxy_url = Some(proxy.parse().unwrap());
        let client = tls::client(config).unwrap();
        for _ in 0..2 {
            assert_eq!(client.apiserver_version().await.unwrap().minor, "33");
        }
        // kube's attempt, then the fallback's two requests: all via the proxy.
        assert!(tunnels.load(Ordering::SeqCst) >= 3);
    }

    #[tokio::test]
    async fn another_certificate_from_the_same_ca_is_still_rejected() {
        let url = api_server();
        let client = tls::client(config(&url, &["sibling"])).unwrap();
        let error = client.apiserver_version().await.unwrap_err();
        assert!(is_unknown_issuer(&error), "{error:?}");
    }

    /// The normal case, through kube's client alone.
    #[tokio::test]
    async fn the_issuing_ca_connects_without_the_fallback() {
        let url = api_server();
        assert!(LeafTrustLayer::for_config(&config(&url, &["ca"])).is_none());
        let client = tls::client(config(&url, &["ca"])).unwrap();
        assert_eq!(client.apiserver_version().await.unwrap().minor, "33");
    }

    #[test]
    fn only_a_kubeconfig_listing_a_server_certificate_gets_the_fallback() {
        let url = "https://127.0.0.1:6443";
        assert!(LeafTrustLayer::for_config(&config(url, &["server"])).is_some());
        assert!(LeafTrustLayer::for_config(&config(url, &["ca", "server"])).is_some());

        assert!(LeafTrustLayer::for_config(&config(url, &["ca"])).is_none());
        assert!(LeafTrustLayer::for_config(&Config::new(url.parse().unwrap())).is_none());
        let mut proxied = config(url, &["ca"]);
        proxied.proxy_url = Some("http://proxy.example:3128".parse().unwrap());
        assert!(LeafTrustLayer::for_config(&proxied).is_none());
        let mut insecure = config(url, &["server"]);
        insecure.accept_invalid_certs = true;
        assert!(LeafTrustLayer::for_config(&insecure).is_none());
    }

    #[test]
    fn only_unknown_issuer_triggers_the_retry() {
        let wrapped = |e: rustls::Error| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
        assert!(is_unknown_issuer(&wrapped(
            rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer)
        )));
        for other in [
            rustls::Error::InvalidCertificate(CertificateError::Expired),
            rustls::Error::InvalidCertificate(CertificateError::NotValidForName),
            rustls::Error::InvalidCertificate(CertificateError::BadSignature),
        ] {
            assert!(!is_unknown_issuer(&wrapped(other)));
        }
        assert!(!is_unknown_issuer(&std::io::Error::from(
            std::io::ErrorKind::ConnectionRefused
        )));
    }
}
