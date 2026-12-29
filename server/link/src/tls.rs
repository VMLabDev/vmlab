//! TLS 1.3 between two sides that know each other's key (section 2.1 of the
//! design), up to the answer to the first bytes of the client.
//!
//! Both sides show a raw public key (RFC 7250) and prove that they have the
//! private one. There is no certificate and no authority. Each setting that
//! matters is written out here, because other parts of the same build turn on
//! more of rustls than this connection may use (C9).

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use rustls::client::Resumption;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls13_signature_with_raw_key};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage};
use rustls::version::TLS13;
use rustls::{
    AlertDescription, CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName,
    NoKeyLog, ServerConfig, SignatureScheme,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

use super::hello::{Answer, GREETING, Purpose};
use super::key::{Fingerprint, KeyPair, PublicKey};
use super::limits;

/// The key that a client expects from its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerKey {
    /// The stored key of a paired server.
    Key(PublicKey),
    /// From the command of a pairing, when nothing else is known yet.
    Fingerprint(Fingerprint),
}

/// Which clients may finish the handshake. The port service answers from its
/// list, and lets unknown keys in while a pairing is open (C11).
///
/// At this point the client has only named the key. That it has the private one
/// is proved when [`Server::accept`] returns.
pub trait ClientKeys: Send + Sync {
    fn admit(&self, key: PublicKey) -> bool;
}

impl<F: Fn(PublicKey) -> bool + Send + Sync> ClientKeys for F {
    fn admit(&self, key: PublicKey) -> bool {
        self(key)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("the other side did not finish the handshake in time")]
    Timeout,
    /// The client: C3.
    #[error(
        "the server has another key than the one that this machine knows. Either it was set up \
         again, or another machine answers at its address"
    )]
    WrongServerKey,
    /// The client: C10.
    #[error(
        "this server does not know this machine. It was removed there, or the server was set up \
         again. Pair it again"
    )]
    NotKnown,
    /// The server: C10. The key is the one that was not admitted.
    #[error("the key of the client is not known")]
    UnknownClient,
    #[error("the other side does not speak the protocol of vmlab")]
    NotVmlab,
    #[error("the connection failed: {0}")]
    Io(#[source] io::Error),
}

/// The socket options of C19. Call it for each TCP connection on both sides.
pub fn tune(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    socket2::SockRef::from(stream).set_tcp_notsent_lowat(limits::NOT_SENT)
}

fn provider() -> CryptoProvider {
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![
        aws_lc_rs::kx_group::X25519MLKEM768,
        aws_lc_rs::kx_group::X25519,
    ];
    provider.cipher_suites = vec![
        aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384,
        aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256,
        aws_lc_rs::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
    ];
    provider
}

/// A refusal for which rustls sends the alert `access_denied`.
fn denied() -> rustls::Error {
    CertificateError::ApplicationVerificationFailure.into()
}

fn is_denied(error: &io::Error) -> bool {
    tls_error(error) == Some(&denied())
}

fn tls_error(error: &io::Error) -> Option<&rustls::Error> {
    error.get_ref()?.downcast_ref()
}

fn read_key(der: &CertificateDer<'_>) -> Result<PublicKey, rustls::Error> {
    PublicKey::from_der(der).ok_or_else(denied)
}

fn check_signature(
    message: &[u8],
    key: &CertificateDer<'_>,
    signature: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, rustls::Error> {
    verify_tls13_signature_with_raw_key(
        message,
        &SubjectPublicKeyInfoDer::from(key.as_ref()),
        signature,
        &aws_lc_rs::default_provider().signature_verification_algorithms,
    )
}

fn no_tls12() -> rustls::Error {
    rustls::Error::General("TLS 1.2 is not spoken here".into())
}

#[derive(Debug)]
struct CheckServer(ServerKey);

impl ServerCertVerifier for CheckServer {
    fn verify_server_cert(
        &self,
        key: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let key = read_key(key)?;
        let expected = match self.0 {
            ServerKey::Key(expected) => key == expected,
            ServerKey::Fingerprint(expected) => key.fingerprint() == expected,
        };
        expected
            .then(ServerCertVerified::assertion)
            .ok_or_else(denied)
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        check_signature(message, key, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

struct CheckClient(Arc<dyn ClientKeys>);

impl std::fmt::Debug for CheckClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CheckClient")
    }
}

impl ClientCertVerifier for CheckClient {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn verify_client_cert(
        &self,
        key: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let key = read_key(key)?;
        self.0
            .admit(key)
            .then(ClientCertVerified::assertion)
            .ok_or_else(denied)
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        key: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        check_signature(message, key, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// Counts what is read until the other side has proved its key.
pub struct Limited<S> {
    stream: S,
    /// `None` after the handshake.
    left: Option<usize>,
}

impl<S> Limited<S> {
    pub(super) fn new(stream: S) -> Self {
        Self {
            stream,
            left: Some(limits::HANDSHAKE_DATA),
        }
    }

    pub fn get_ref(&self) -> &S {
        &self.stream
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Limited<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let Some(left) = self.left else {
            return Pin::new(&mut self.stream).poll_read(cx, out);
        };
        if left == 0 {
            return Poll::Ready(Err(io::Error::other("too much data for a handshake")));
        }
        let most = left.min(out.remaining());
        let mut part = ReadBuf::new(out.initialize_unfilled_to(most));
        ready!(Pin::new(&mut self.stream).poll_read(cx, &mut part))?;
        let count = part.filled().len();
        out.advance(count);
        self.left = Some(left - count);
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Limited<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, data)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }
}

/// The client's half: its key pair for one server, and the key of that server.
#[derive(Clone)]
pub struct Client {
    config: Arc<ClientConfig>,
}

pub type ClientStream<S> = client::TlsStream<Limited<S>>;
pub type ServerStream<S> = server::TlsStream<Limited<S>>;

impl Client {
    pub fn new(pair: &KeyPair, server: ServerKey) -> Self {
        let mut config = ClientConfig::builder_with_provider(Arc::new(provider()))
            .with_protocol_versions(&[&TLS13])
            .expect("the provider has suites for TLS 1.3")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(CheckServer(server)))
            .with_client_cert_resolver(Arc::new(
                rustls::client::AlwaysResolvesClientRawPublicKeys::new(pair.tls()),
            ));
        config.resumption = Resumption::disabled();
        config.enable_early_data = false;
        config.enable_sni = false;
        config.key_log = Arc::new(NoKeyLog);
        Self {
            config: Arc::new(config),
        }
    }

    /// Does the handshake, sends the purpose with `message` behind it, and
    /// reads the answer. In TLS 1.3 the client is done before the server has
    /// checked its key, so only the answer says that the connection is up (C7).
    pub async fn connect<S>(
        &self,
        stream: S,
        purpose: Purpose,
        message: &[u8],
    ) -> Result<(ClientStream<S>, Answer), TlsError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        timeout(limits::HANDSHAKE_TIME, async {
            // rustls wants a name. It is not sent, and nothing compares it.
            let name = ServerName::try_from("vmlab").expect("a valid name");
            let mut stream = TlsConnector::from(self.config.clone())
                .connect(name, Limited::new(stream))
                .await
                .map_err(|error| {
                    if is_denied(&error) {
                        TlsError::WrongServerKey
                    } else {
                        TlsError::Io(error)
                    }
                })?;
            stream.get_mut().0.left = None;

            let mut first = purpose.greeting().to_vec();
            first.extend_from_slice(message);
            // A server that refused the key has closed its end already. Why it
            // did so is still there to be read.
            let sent = async {
                stream.write_all(&first).await?;
                stream.flush().await
            }
            .await;
            match (stream.read_u8().await, sent) {
                (Ok(answer), _) => Ok((stream, Answer::from_byte(answer))),
                (Err(error), sent) => Err(match tls_error(&error) {
                    Some(rustls::Error::AlertReceived(AlertDescription::AccessDenied)) => {
                        TlsError::NotKnown
                    }
                    Some(_) => TlsError::Io(error),
                    None => TlsError::Io(sent.err().unwrap_or(error)),
                }),
            }
        })
        .await
        .map_err(|_| TlsError::Timeout)?
    }
}

/// The key that the server has proved. A client that knew only the fingerprint
/// stores it.
pub fn server_key<S>(stream: &ClientStream<S>) -> Option<PublicKey> {
    PublicKey::from_der(stream.get_ref().1.peer_certificates()?.first()?)
}

/// The server's half.
#[derive(Clone)]
pub struct Server {
    pub(crate) config: Arc<ServerConfig>,
}

/// A client that proved a key which [`ClientKeys`] admits, and said what it
/// wants. The caller answers with one byte.
pub struct Greeted<S> {
    pub stream: ServerStream<S>,
    pub key: PublicKey,
    pub purpose: Purpose,
}

impl Server {
    pub fn new(pair: &KeyPair, clients: Arc<dyn ClientKeys>) -> Self {
        let mut config = ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_protocol_versions(&[&TLS13])
            .expect("the provider has suites for TLS 1.3")
            .with_client_cert_verifier(Arc::new(CheckClient(clients)))
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(pair.tls())));
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        config.max_early_data_size = 0;
        config.send_half_rtt_data = false;
        config.key_log = Arc::new(NoKeyLog);
        Self {
            config: Arc::new(config),
        }
    }

    /// Does the handshake and reads the first bytes, all within
    /// [`limits::HANDSHAKE_TIME`].
    pub async fn accept<S>(&self, stream: S) -> Result<Greeted<S>, TlsError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        timeout(limits::HANDSHAKE_TIME, async {
            let accepted = TlsAcceptor::from(self.config.clone())
                .accept(Limited::new(stream))
                .into_fallible()
                .await;
            let mut stream = match accepted {
                Ok(stream) => stream,
                Err((error, stream)) => {
                    let unknown = is_denied(&error);
                    let_go(stream).await;
                    return Err(if unknown {
                        TlsError::UnknownClient
                    } else {
                        TlsError::Io(error)
                    });
                }
            };
            let key = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|keys| PublicKey::from_der(keys.first()?))
                .ok_or(TlsError::UnknownClient)?;
            let mut greeting = [0; GREETING];
            stream
                .read_exact(&mut greeting)
                .await
                .map_err(TlsError::Io)?;
            let purpose = Purpose::from_greeting(&greeting).ok_or(TlsError::NotVmlab)?;
            stream.get_mut().0.left = None;
            Ok(Greeted {
                stream,
                key,
                purpose,
            })
        })
        .await
        .map_err(|_| TlsError::Timeout)?
    }
}

/// Closes a connection whose handshake failed so that the other side can read
/// the alert: a close with data that nobody read would throw the alert away.
async fn let_go<S: AsyncRead + AsyncWrite + Unpin>(mut stream: Limited<S>) {
    const WAIT: Duration = Duration::from_millis(500);
    let _ = timeout(WAIT, async {
        let _ = stream.shutdown().await;
        let mut rest = [0; 1024];
        while matches!(stream.read(&mut rest).await, Ok(1..)) {}
    })
    .await;
}
