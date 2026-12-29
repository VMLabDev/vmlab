//! The connection over real sockets and TLS, and over a pipe in memory with
//! the clock of tokio stopped where a test waits for time to pass.

use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::AlwaysResolvesServerRawPublicKeys;
use rustls::{
    ClientConfig, DigitallySignedStruct, NamedGroup, ProtocolVersion, ServerConfig, SignatureScheme,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::conn::{Channel, Connection};
use super::frame::{Frame, Violation};
use super::hello::{Answer, Hello, Purpose, exchange};
use super::key::{KeyPair, PublicKey};
use super::limits;
use super::mux::{ByeCode, ChannelError, End, Kind, Mux, OpenError, RefuseCode, ResetCode, Side};
use super::tls::{Client, Greeted, Server, ServerKey, TlsError, tune};

fn new_key() -> KeyPair {
    let dir = tempfile::tempdir().unwrap();
    KeyPair::load_or_create(&dir.path().join("key")).unwrap()
}

async fn sockets() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, server) = tokio::join!(TcpStream::connect(address), listener.accept());
    let (client, server) = (client.unwrap(), server.unwrap().0);
    tune(&client).unwrap();
    tune(&server).unwrap();
    (client, server)
}

fn only(key: PublicKey) -> Arc<dyn super::tls::ClientKeys> {
    Arc::new(move |other: PublicKey| other == key)
}

type Handshake = (
    Result<(super::tls::ClientStream<TcpStream>, Answer), TlsError>,
    Result<Greeted<TcpStream>, TlsError>,
);

/// One handshake over TCP. The server answers `Yes` when it gets that far.
async fn handshake(client: Client, server: Server) -> Handshake {
    let (near, far) = sockets().await;
    tokio::join!(client.connect(near, Purpose::Connect, b""), async {
        let mut greeted = server.accept(far).await?;
        greeted
            .stream
            .write_all(&[Answer::Yes.byte()])
            .await
            .unwrap();
        greeted.stream.flush().await.unwrap();
        Ok(greeted)
    })
}

/// A client and a server that know each other, over TLS and TCP.
async fn pair() -> (Connection, Connection) {
    let (client, server) = (new_key(), new_key());
    let (near, far) = handshake(
        Client::new(&client, ServerKey::Key(server.public())),
        Server::new(&server, only(client.public())),
    )
    .await;
    let (mut near, mut far) = (near.unwrap().0, far.unwrap().stream);
    let hello = Hello::new("test", Some([1; 16]));
    let own = Hello::new("test", None);
    let (a, b) = tokio::join!(
        exchange(&mut near, Side::Client, &hello),
        exchange(&mut far, Side::Server, &own)
    );
    assert_eq!((a.unwrap().0, b.unwrap().0), (1, 1));
    (
        Connection::start(near, Side::Client),
        Connection::start(far, Side::Server),
    )
}

/// A client and a server over a pipe in memory.
fn piped() -> (Connection, Connection) {
    let (near, far) = tokio::io::duplex(64 * 1024);
    (
        Connection::start(near, Side::Client),
        Connection::start(far, Side::Server),
    )
}

async fn channel(client: &Connection, server: &Connection, kind: Kind) -> (Channel, Channel) {
    let (near, far) = tokio::join!(client.open(kind, b""), async {
        server.next().await.unwrap().accept()
    });
    (near.unwrap(), far)
}

fn cause(error: &std::io::Error) -> &ChannelError {
    error.get_ref().unwrap().downcast_ref().unwrap()
}

// ---- TLS -----------------------------------------------------------------

#[tokio::test]
async fn sides_that_know_each_other_connect_with_tls_1_3() {
    let (client, server) = (new_key(), new_key());
    for expected in [
        ServerKey::Key(server.public()),
        ServerKey::Fingerprint(server.public().fingerprint()),
    ] {
        let (near, far) = handshake(
            Client::new(&client, expected),
            Server::new(&server, only(client.public())),
        )
        .await;
        let (mut near, answer) = near.unwrap();
        let mut far = far.unwrap();
        assert_eq!(answer, Answer::Yes);
        assert_eq!(far.key, client.public());
        assert_eq!(far.purpose, Purpose::Connect);
        let tls = near.get_ref().1;
        assert_eq!(tls.protocol_version(), Some(ProtocolVersion::TLSv1_3));
        assert_eq!(
            tls.negotiated_key_exchange_group().unwrap().name(),
            NamedGroup::X25519MLKEM768
        );
        // A ticket would come with the first data of the server.
        far.stream.write_all(b"data").await.unwrap();
        far.stream.flush().await.unwrap();
        near.read_exact(&mut [0; 4]).await.unwrap();
        assert_eq!(near.get_ref().1.tls13_tickets_received(), 0);
    }
}

#[tokio::test]
async fn a_server_with_a_wrong_key_gets_nothing_from_the_client() {
    let (client, server, wrong) = (new_key(), new_key(), new_key());
    for expected in [
        ServerKey::Key(wrong.public()),
        ServerKey::Fingerprint(wrong.public().fingerprint()),
    ] {
        let (near, far) = handshake(
            Client::new(&client, expected),
            Server::new(&server, Arc::new(|_: PublicKey| true)),
        )
        .await;
        let error = near.err().expect("the key is wrong");
        assert!(matches!(error, TlsError::WrongServerKey), "{error}");
        // Neither a key of the client nor its first bytes.
        assert!(matches!(far, Err(TlsError::Io(_))));
    }
}

#[tokio::test]
async fn a_client_with_an_unknown_key_is_told_only_that() {
    let (client, server) = (new_key(), new_key());
    for _ in 0..20 {
        let (near, far) = handshake(
            Client::new(&client, ServerKey::Key(server.public())),
            Server::new(&server, only(new_key().public())),
        )
        .await;
        let error = near.err().expect("the key is not known");
        assert!(matches!(error, TlsError::NotKnown), "{error:?}");
        assert!(matches!(far, Err(TlsError::UnknownClient)));
    }
}

/// A client that takes each server and does not have to be ours.
#[derive(Debug)]
struct TakesAll {
    raw_keys: bool,
}

impl ServerCertVerifier for TakesAll {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        self.raw_keys
    }
}

#[derive(Debug)]
struct NoKey;

impl rustls::client::ResolvesClientCert for NoKey {
    fn resolve(
        &self,
        _: &[&[u8]],
        _: &[SignatureScheme],
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        None
    }

    fn only_raw_public_keys(&self) -> bool {
        true
    }

    fn has_certs(&self) -> bool {
        true
    }
}

fn foreign_client(
    versions: &[&'static rustls::SupportedProtocolVersion],
    raw_keys: bool,
) -> ClientConfig {
    ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(versions)
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(TakesAll { raw_keys }))
        .with_no_client_auth()
}

/// What each side says when a foreign client meets our server.
async fn foreign(config: ClientConfig) -> (String, String) {
    let server = Server::new(&new_key(), Arc::new(|_: PublicKey| true));
    let (near, far) = sockets().await;
    let (near, far) = tokio::join!(
        async {
            let mut stream = TlsConnector::from(Arc::new(config))
                .connect(ServerName::try_from("vmlab").unwrap(), near)
                .await?;
            stream.read_u8().await
        },
        server.accept(far)
    );
    (
        near.expect_err("the server refuses").to_string(),
        far.err().expect("the server refuses").to_string(),
    )
}

#[tokio::test]
async fn a_client_without_a_key_is_refused() {
    // It says that it can show a raw key, and then shows none.
    let mut config = foreign_client(&[&rustls::version::TLS13], true);
    config.client_auth_cert_resolver = Arc::new(NoKey);
    let (near, far) = foreign(config).await;
    assert!(near.contains("CertificateRequired"), "{near}");
    assert!(far.contains("no certificates"), "{far}");
    // It does not even say so.
    let (near, far) = foreign(foreign_client(&[&rustls::version::TLS13], true)).await;
    assert!(near.contains("fatal alert"), "{near}");
    assert!(far.contains("incompatible"), "{far}");
}

/// The public key of `shown`, and the private one of `own`.
fn liar(shown: &KeyPair, own: &KeyPair) -> Arc<rustls::sign::CertifiedKey> {
    let shown = CertificateDer::from(shown.public().to_der().to_vec());
    let own = own.tls().key.clone();
    Arc::new(rustls::sign::CertifiedKey::new(vec![shown], own))
}

#[tokio::test]
async fn a_public_key_without_its_private_one_is_worth_nothing() {
    let (known, attacker) = (new_key(), new_key());
    let liar = liar(&known, &attacker);
    // A client that shows the key of a paired one.
    let mut config = foreign_client(&[&rustls::version::TLS13], true);
    let resolver = rustls::client::AlwaysResolvesClientRawPublicKeys::new(liar.clone());
    config.client_auth_cert_resolver = Arc::new(resolver);
    let (near, far) = foreign(config).await;
    assert!(near.contains("DecryptError"), "{near}");
    assert!(far.contains("BadSignature"), "{far}");

    // A machine that shows the key of the server, which everybody can see.
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(liar)));
    let config = Arc::new(config);
    for expected in [
        ServerKey::Key(known.public()),
        ServerKey::Fingerprint(known.public().fingerprint()),
    ] {
        let (near, far) = sockets().await;
        let client = Client::new(&new_key(), expected);
        let (near, far) = tokio::join!(
            client.connect(near, Purpose::Pair, b"the code"),
            TlsAcceptor::from(config.clone()).accept(far)
        );
        let error = near.err().expect("it has not proved the key").to_string();
        assert!(error.contains("BadSignature"), "{error}");
        assert!(far.is_err(), "the client went on");
    }
}

#[tokio::test]
async fn a_client_that_speaks_only_of_certificates_is_refused() {
    let (near, far) = foreign(foreign_client(&[&rustls::version::TLS13], false)).await;
    assert!(near.contains("fatal alert"), "{near}");
    assert!(far.contains("incompatible"), "{far}");
}

#[tokio::test]
async fn an_older_tls_version_is_refused_on_both_sides() {
    let (near, far) = foreign(foreign_client(&[&rustls::version::TLS12], true)).await;
    assert!(near.contains("ProtocolVersion"), "{near}");
    assert!(far.contains("incompatible"), "{far}");

    // A server that has our key, and speaks only TLS 1.2.
    let key = new_key();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(key.tls())));
    let (near, far) = sockets().await;
    let client = Client::new(&new_key(), ServerKey::Key(key.public()));
    let (near, far) = tokio::join!(
        client.connect(near, Purpose::Connect, b""),
        TlsAcceptor::from(Arc::new(config)).accept(far)
    );
    assert!(matches!(near, Err(TlsError::Io(_))));
    assert!(far.is_err());
}

#[tokio::test]
async fn bytes_that_are_no_handshake_are_refused() {
    let server = Server::new(&new_key(), Arc::new(|_: PublicKey| true));
    let (mut near, far) = sockets().await;
    near.write_all(b"GET / HTTP/1.1\r\nHost: lab\r\n\r\n")
        .await
        .unwrap();
    assert!(matches!(server.accept(far).await, Err(TlsError::Io(_))));
}

#[tokio::test]
async fn a_handshake_may_not_be_longer_than_its_limit() {
    // Records that rustls takes without an end: a message of 16 MB in parts.
    let server = Server::new(&new_key(), Arc::new(|_: PublicKey| true));
    let (mut near, far) = tokio::io::duplex(1024 * 1024);
    let sender = async move {
        let mut sent = 0;
        let mut record = vec![22, 3, 1, 0x40, 0];
        record.extend([1, 0xff, 0xff, 0xff]);
        record.resize(5 + 0x4000, 0);
        while near.write_all(&record).await.is_ok() {
            sent += record.len();
            assert!(sent < 4 * 1024 * 1024, "nobody stops this");
            tokio::task::yield_now().await;
        }
    };
    let (_, result) = tokio::join!(sender, server.accept(far));
    assert!(result.is_err());

    // The counter alone, without what rustls thinks of the bytes.
    let (mut near, far) = tokio::io::duplex(1024 * 1024);
    near.write_all(&vec![7; limits::HANDSHAKE_DATA + 1])
        .await
        .unwrap();
    let mut limited = super::tls::Limited::new(far);
    let mut read = vec![0; limits::HANDSHAKE_DATA];
    limited.read_exact(&mut read).await.unwrap();
    assert!(read.iter().all(|byte| *byte == 7));
    assert!(limited.read_u8().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_side_that_stops_in_the_handshake_is_let_go() {
    let start = Instant::now();
    let server = Server::new(&new_key(), Arc::new(|_: PublicKey| true));
    let (_near, far) = tokio::io::duplex(1024);
    assert!(matches!(server.accept(far).await, Err(TlsError::Timeout)));

    let client = Client::new(&new_key(), ServerKey::Key(new_key().public()));
    let (near, _far) = tokio::io::duplex(1024 * 1024);
    let result = client.connect(near, Purpose::Connect, b"").await;
    assert!(matches!(result, Err(TlsError::Timeout)));
    assert_eq!(start.elapsed().as_secs(), 20);
}

// ---- Channels ------------------------------------------------------------

#[tokio::test]
async fn many_channels_carry_their_own_data_both_ways() {
    let (client, server) = pair().await;
    let echo = tokio::spawn(async move {
        while let Some(incoming) = server.next().await {
            tokio::spawn(async move {
                let mark = incoming.data()[0];
                let mut channel = incoming.accept();
                let mut data = Vec::new();
                channel.read_to_end(&mut data).await.unwrap();
                assert!(data.iter().all(|byte| *byte == mark));
                channel.write_all(&data).await.unwrap();
                channel.shutdown().await.unwrap();
            });
        }
        server.ended().await
    });
    let client = Arc::new(client);
    let tasks: Vec<_> = (0..50u8)
        .map(|mark| {
            let client = client.clone();
            tokio::spawn(async move {
                let kind = Kind::ALL[usize::from(mark) % Kind::ALL.len()];
                let mut channel = client.open(kind, &[mark]).await.unwrap();
                let len = usize::from(mark) * 20_011;
                channel.write_all(&vec![mark; len]).await.unwrap();
                channel.shutdown().await.unwrap();
                let mut back = Vec::new();
                channel.read_to_end(&mut back).await.unwrap();
                assert!(back.len() == len && back.iter().all(|byte| *byte == mark));
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(client.close(ByeCode::Ended).await, End::Here);
    assert_eq!(echo.await.unwrap(), End::Bye(ByeCode::Ended));
}

#[tokio::test]
async fn a_large_transfer_is_complete_and_its_window_grows() {
    let (client, server) = pair().await;
    let (mut near, mut far) = channel(&client, &server, Kind::Files).await;
    let len = 64 * 1024 * 1024;
    let sender = tokio::spawn(async move {
        let mut sent = 0usize;
        while sent < len {
            let block: Vec<u8> = (sent..sent + 65_536).map(|n| (n / 7) as u8).collect();
            far.write_all(&block).await.unwrap();
            sent += block.len();
        }
        far.shutdown().await.unwrap();
        far
    });
    let mut at = 0;
    let mut block = vec![0; 100_000];
    loop {
        let count = near.read(&mut block).await.unwrap();
        if count == 0 {
            break;
        }
        for (n, byte) in block[..count].iter().enumerate() {
            assert_eq!(*byte, ((at + n) / 7) as u8);
        }
        at += count;
    }
    assert_eq!(at, len);
    sender.await.unwrap();
}

#[tokio::test]
async fn a_reader_that_stands_still_stops_only_its_channel() {
    let (client, server) = pair().await;
    let (mut stuck, _never_read) = channel(&client, &server, Kind::Files).await;
    let writer = tokio::spawn(async move {
        let mut sent = 0;
        let block = [0; 4096];
        while let Ok(result) = timeout(Duration::from_millis(500), stuck.write(&block)).await {
            sent += result.unwrap();
        }
        (stuck, sent)
    });
    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    for round in 0..200u8 {
        near.write_all(&[round]).await.unwrap();
        assert_eq!(far.read_u8().await.unwrap(), round);
        far.write_all(&[round]).await.unwrap();
        assert_eq!(near.read_u8().await.unwrap(), round);
    }
    let (_stuck, sent) = writer.await.unwrap();
    assert_eq!(sent, limits::BULK_WINDOW as usize + limits::SEND_BUFFER);
}

#[tokio::test]
async fn a_small_message_is_fast_beside_a_large_transfer() {
    let (client, server) = pair().await;
    let (mut up, mut up_far) = channel(&client, &server, Kind::Files).await;
    let (mut down, mut down_far) = channel(&client, &server, Kind::Forward).await;
    let block = vec![0; 256 * 1024];
    let bulk = [
        tokio::spawn({
            let block = block.clone();
            async move { while up.write_all(&block).await.is_ok() {} }
        }),
        tokio::spawn(async move { while down_far.write_all(&block).await.is_ok() {} }),
        tokio::spawn(async move {
            let mut out = vec![0; 256 * 1024];
            while up_far.read(&mut out).await.is_ok_and(|n| n > 0) {}
        }),
        tokio::spawn(async move {
            let mut out = vec![0; 256 * 1024];
            while down.read(&mut out).await.is_ok_and(|n| n > 0) {}
        }),
    ];
    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    let echo = tokio::spawn(async move {
        while let Ok(byte) = far.read_u8().await {
            far.write_all(&[byte]).await.unwrap();
        }
    });
    let mut times = Vec::new();
    for _ in 0..200 {
        let start = std::time::Instant::now();
        near.write_all(&[1]).await.unwrap();
        near.read_u8().await.unwrap();
        times.push(start.elapsed());
    }
    times.sort();
    // The two windows alone hold several megabytes, and a message that had to
    // wait behind them would take far longer. The limit is wide, because other
    // tests run at the same time.
    assert!(times[100] < Duration::from_millis(100), "{:?}", times[100]);
    client.close(ByeCode::Ended).await;
    for task in bulk {
        task.await.unwrap();
    }
    echo.await.unwrap();
}

#[tokio::test]
async fn a_message_has_its_limit() {
    let (client, server) = piped();
    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    let long = vec![9; limits::MESSAGE];
    let sender = tokio::spawn(async move {
        near.send_message(b"").await.unwrap();
        near.send_message(&long).await.unwrap();
        assert!(near.send_message(&[0; limits::MESSAGE + 1]).await.is_err());
        // What a side without this check would send.
        near.write_all(&(limits::MESSAGE as u32 + 1).to_le_bytes())
            .await
            .unwrap();
        near.read_u8().await.unwrap_err()
    });
    assert_eq!(far.read_message().await.unwrap().unwrap(), b"");
    assert_eq!(
        far.read_message().await.unwrap().unwrap().len(),
        limits::MESSAGE
    );
    let error = far.read_message().await.unwrap_err();
    assert_eq!(
        cause(&error),
        &ChannelError::ResetHere(ResetCode::BadMessage)
    );
    let error = sender.await.unwrap();
    assert_eq!(
        cause(&error),
        &ChannelError::ResetByPeer(ResetCode::BadMessage)
    );

    // The connection goes on, and a message that is cut off is no message.
    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    near.write_all(&[5, 0, 0, 0, 1]).await.unwrap();
    near.shutdown().await.unwrap();
    assert!(far.read_message().await.is_err());
    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    near.shutdown().await.unwrap();
    assert!(far.read_message().await.unwrap().is_none());
}

#[tokio::test]
async fn channels_are_refused_by_the_program_and_over_the_limit() {
    let (client, server) = piped();
    let (refused, ()) = tokio::join!(client.open(Kind::Vnc, b"lab/web"), async {
        let incoming = server.next().await.unwrap();
        assert_eq!(incoming.kind(), Kind::Vnc);
        assert_eq!(incoming.data(), b"lab/web");
        incoming.refuse(RefuseCode::NotAllowed, "no \x1b[2Jconsole");
    });
    assert_eq!(
        refused.err().unwrap().to_string(),
        "the channel was refused: not allowed (no \u{fffd}[2Jconsole)"
    );
    assert_eq!(
        server.open(Kind::Status, b"").await.err(),
        Some(OpenError::NotTheClient)
    );
    let long = [0; limits::OPEN_DATA + 1];
    assert_eq!(
        client.open(Kind::Status, &long).await.err(),
        Some(OpenError::DataTooLong)
    );

    let mut channels = Vec::new();
    for _ in 0..limits::CHANNELS {
        channels.push(channel(&client, &server, Kind::Command).await);
    }
    assert_eq!(
        client.open(Kind::Command, b"").await.err(),
        Some(OpenError::TooMany)
    );
    // The first 64 KiB of a window are there for each of them.
    for (near, _) in &mut channels {
        near.write_all(&[1; limits::BASE_WINDOW as usize])
            .await
            .unwrap();
    }
    for (_, far) in &mut channels {
        far.read_exact(&mut [0; limits::BASE_WINDOW as usize])
            .await
            .unwrap();
    }
    // One that ends makes room, as soon as both sides know it.
    channels.pop();
    let again = async {
        loop {
            match client.open(Kind::Command, b"").await {
                Ok(channel) => return channel,
                Err(OpenError::TooMany | OpenError::Refused { .. }) => {
                    tokio::task::yield_now().await;
                }
                Err(error) => panic!("{error}"),
            }
        }
    };
    let (_near, _far) = tokio::join!(again, async { server.next().await.unwrap().accept() });
}

#[tokio::test]
async fn a_channel_that_is_dropped_ends_and_one_that_is_finished_arrives() {
    let (client, server) = piped();
    let (near, mut far) = channel(&client, &server, Kind::Command).await;
    drop(near);
    let error = far.read_u8().await.unwrap_err();
    assert_eq!(
        cause(&error),
        &ChannelError::ResetByPeer(ResetCode::Cancelled)
    );
    assert!(far.write_all(b"x").await.is_err());

    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    near.write_all(&[3; 200_000]).await.unwrap();
    near.shutdown().await.unwrap();
    assert!(near.write_all(b"x").await.is_err());
    drop(near);
    // The other side may still send. Nobody wants it, and nothing stands still.
    far.write_all(&[4; 500_000]).await.unwrap();
    let mut data = Vec::new();
    far.read_to_end(&mut data).await.unwrap();
    assert_eq!(data.len(), 200_000);
}

#[tokio::test]
async fn an_open_that_the_caller_gives_up_leaves_nothing() {
    let (client, server) = piped();
    for _ in 0..3 * limits::CHANNELS {
        let open = client.open(Kind::Files, b"");
        assert!(timeout(Duration::ZERO, open).await.is_err());
    }
    let (near, _far) = tokio::join!(client.open(Kind::Status, b""), async {
        loop {
            let incoming = server.next().await.unwrap();
            if incoming.kind() == Kind::Status {
                return incoming.accept();
            }
        }
    });
    near.unwrap();
}

#[test]
fn an_open_that_is_given_up_early_keeps_its_place() {
    let now = Instant::now();
    let mut client = Mux::new(Side::Client, now);
    let mut server = Mux::new(Side::Server, now);
    let first = client.open(Kind::Files, b"", now).unwrap();
    client.open(Kind::Command, b"", now).unwrap();
    client.release(first, now);
    let mut bytes = Vec::new();
    while client.next_frame(&mut bytes) {}
    let mut decoder = super::frame::Decoder::new();
    decoder.space()[..bytes.len()].copy_from_slice(&bytes);
    decoder.filled(bytes.len());
    while let Some(frame) = decoder.next_frame().unwrap() {
        server.handle(frame, now).unwrap();
    }
    assert_eq!(server.next_offer().unwrap().kind, Kind::Command);
    assert_eq!(server.next_offer(), None);
    client.check();
    server.check();
}

// ---- The end -------------------------------------------------------------

#[tokio::test]
async fn an_orderly_end_reaches_both_sides_with_its_reason() {
    let (client, server) = pair().await;
    let (mut near, _far) = channel(&client, &server, Kind::Command).await;
    let start = std::time::Instant::now();
    assert_eq!(server.close(ByeCode::GoingDown).await, End::Here);
    // The other side answers with its own close, so nobody waits.
    assert!(start.elapsed() < limits::BYE_WAIT);
    assert_eq!(client.ended().await, End::Bye(ByeCode::GoingDown));
    let error = near.read_u8().await.unwrap_err();
    assert_eq!(
        cause(&error),
        &ChannelError::Ended(End::Bye(ByeCode::GoingDown))
    );
    assert!(client.open(Kind::Status, b"").await.is_err());
    assert!(server.next().await.is_none());

    let (client, server) = pair().await;
    drop(client);
    assert_eq!(server.ended().await, End::Bye(ByeCode::Ended));
}

#[tokio::test(start_paused = true)]
async fn a_side_that_ends_does_not_wait_for_ever() {
    // The other side reads the end and does not close. The clock only moves
    // while nothing runs, so this also shows that the wait is no busy loop.
    let start = Instant::now();
    let (server, mut far) = raw(Side::Server).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(server.close(ByeCode::Ended).await, End::Here);
    assert_eq!(start.elapsed(), Duration::from_secs(1) + limits::BYE_WAIT);
    let mut sent = Vec::new();
    far.read_to_end(&mut sent).await.unwrap();
    assert_eq!(sent, encoded(&[Frame::Bye(1)]));
}

/// A connection whose write is stuck: the pipe is full in the middle of a
/// transfer, and the other side does not read.
async fn stuck() -> (Connection, Channel, DuplexStream) {
    let (near, far) = tokio::io::duplex(64 * 1024);
    stuck_on(near, far).await
}

async fn stuck_on<N, F>(near: N, mut far: F) -> (Connection, Channel, F)
where
    N: AsyncRead + AsyncWrite + Send + 'static,
    F: AsyncRead + AsyncWrite + Unpin,
{
    let client = Connection::start(near, Side::Client);
    let open = Frame::Open {
        channel: 1,
        kind: Kind::Files.code(),
        window: 1,
        data: b"",
    };
    let accept = Frame::Accept {
        channel: 1,
        window: limits::MAX_WINDOW,
    };
    let mut asked = vec![0; encoded(&[open]).len()];
    let (channel, ()) = tokio::join!(client.open(Kind::Files, b""), async {
        far.read_exact(&mut asked).await.unwrap();
        far.write_all(&encoded(&[accept])).await.unwrap();
        far.flush().await.unwrap();
    });
    let mut channel = channel.unwrap();
    let full = vec![0; limits::MAX_WINDOW as usize];
    let sent = timeout(Duration::from_secs(1), channel.write_all(&full)).await;
    assert!(sent.is_err(), "the pipe is full");
    (client, channel, far)
}

#[tokio::test(start_paused = true)]
async fn an_end_does_not_wait_for_a_write_that_is_stuck() {
    let (client, _channel, _far) = stuck().await;
    let start = Instant::now();
    let end = timeout(Duration::from_secs(60), client.close(ByeCode::Ended)).await;
    assert_eq!(end, Ok(End::Here));
    assert_eq!(start.elapsed(), limits::BYE_WAIT);
}

#[tokio::test(start_paused = true)]
async fn a_side_that_only_talks_cannot_hold_up_the_end() {
    let (client, _channel, far) = stuck().await;
    let (_unread, mut far) = tokio::io::split(far);
    let talk = async {
        loop {
            let ping = encoded(&[Frame::Ping([1; 8])]);
            if far.write_all(&ping).await.is_err() {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    let start = Instant::now();
    tokio::select! {
        () = talk => unreachable!(),
        end = timeout(Duration::from_secs(60), client.close(ByeCode::Ended)) => {
            assert_eq!(end, Ok(End::Here));
        }
    }
    assert_eq!(start.elapsed(), limits::BYE_WAIT);
}

#[tokio::test(start_paused = true)]
async fn a_dropped_connection_lets_go_of_a_write_that_is_stuck() {
    let (client, _channel, mut far) = stuck().await;
    let start = Instant::now();
    drop(client);
    // Nothing is read here, so only a stream that is gone makes this fail.
    let ping = encoded(&[Frame::Ping([1; 8])]);
    let gone = async {
        while far.write_all(&ping).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    timeout(Duration::from_secs(60), gone).await.unwrap();
    let most = limits::BYE_WAIT + Duration::from_millis(100);
    assert!(start.elapsed() <= most, "{:?}", start.elapsed());
}

#[tokio::test(start_paused = true)]
async fn the_end_of_tls_does_not_wait_for_a_side_that_never_reads() {
    let (client, server) = (new_key(), new_key());
    let to_server = Client::new(&client, ServerKey::Key(server.public()));
    let to_client = Server::new(&server, only(client.public()));
    let (near, far) = tokio::io::duplex(64 * 1024);
    let (near, far) = tokio::join!(to_server.connect(near, Purpose::Connect, b""), async {
        let mut far = to_client.accept(far).await.unwrap().stream;
        far.write_all(&[Answer::Yes.byte()]).await.unwrap();
        far.flush().await.unwrap();
        far
    });
    let (client, _channel, _far) = stuck_on(near.unwrap().0, far).await;
    let start = Instant::now();
    let end = timeout(Duration::from_secs(60), client.close(ByeCode::Ended)).await;
    assert_eq!(end, Ok(End::Here));
    assert_eq!(start.elapsed(), limits::BYE_WAIT);
}

#[tokio::test]
async fn data_that_came_before_the_end_can_still_be_read() {
    let (client, server) = piped();
    let (mut near, mut far) = channel(&client, &server, Kind::Command).await;
    far.write_all(b"last words").await.unwrap();
    far.shutdown().await.unwrap();
    // The answer shows that all before it has arrived.
    channel(&client, &server, Kind::Status).await;
    server.close(ByeCode::Ended).await;
    client.ended().await;
    let mut data = String::new();
    near.read_to_string(&mut data).await.unwrap();
    assert_eq!(data, "last words");
}

async fn raw(side: Side) -> (Connection, DuplexStream) {
    let (near, far) = tokio::io::duplex(4 * 1024 * 1024);
    (Connection::start(near, side), far)
}

fn encoded(frames: &[Frame<'_>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        frame.encode(&mut bytes);
    }
    bytes
}

#[tokio::test]
async fn a_cut_in_the_middle_of_a_frame_is_a_lost_connection() {
    let open = Frame::Open {
        channel: 1,
        kind: Kind::Files.code(),
        window: 1024,
        data: b"",
    };
    let data = Frame::Data {
        channel: 1,
        data: &[1; 100],
    };
    // In the data, and in the header.
    for cut in [1, 103] {
        let (server, mut far) = raw(Side::Server).await;
        far.write_all(&encoded(&[open])).await.unwrap();
        let mut channel = server.next().await.unwrap().accept();
        // The window has to be out before the data comes.
        far.read_exact(&mut [0; 12]).await.unwrap();
        let bytes = encoded(&[data, data]);
        far.write_all(&bytes[..bytes.len() - cut]).await.unwrap();
        drop(far);
        let end = End::Lost("it was cut inside of a frame".into());
        assert_eq!(server.ended().await, end);
        // The part of a frame never reaches the program.
        let mut read = Vec::new();
        let error = channel.read_to_end(&mut read).await.unwrap_err();
        assert_eq!(cause(&error), &ChannelError::Ended(end));
        assert_eq!(read.len(), 100);
    }
}

#[tokio::test]
async fn a_cut_tls_connection_is_no_orderly_end() {
    let (client, server) = (new_key(), new_key());
    let (near, far) = handshake(
        Client::new(&client, ServerKey::Key(server.public())),
        Server::new(&server, only(client.public())),
    )
    .await;
    let connection = Connection::start(far.unwrap().stream, Side::Server);
    // Closes the socket without the last message of TLS, as somebody on the
    // way could.
    drop(near.unwrap().0.into_inner());
    assert!(matches!(connection.ended().await, End::Lost(_)));
}

#[tokio::test]
async fn a_side_that_breaks_a_rule_loses_the_connection() {
    let open = |channel, window| Frame::Open {
        channel,
        kind: Kind::Command.code(),
        window,
        data: b"",
    };
    let data = |channel, len| Frame::Data {
        channel,
        data: &[0; limits::FRAME_DATA][..len],
    };
    let mut too_long = encoded(&[open(1, 1), data(1, 5)]);
    let at = too_long.len() - 13;
    too_long[at..at + 2].copy_from_slice(&(limits::FRAME_DATA as u16 + 1).to_le_bytes());
    for (side, bytes, violation) in [
        (Side::Server, too_long, Violation::TooLong),
        (Side::Server, encoded(&[data(1, 1)]), Violation::NeverOpened),
        (
            Side::Server,
            encoded(&[open(2, 1)]),
            Violation::ChannelNumber,
        ),
        (
            Side::Server,
            encoded(&[open(1, 1), open(1, 1)]),
            Violation::ChannelNumber,
        ),
        (
            Side::Server,
            encoded(&[open(1, limits::MAX_WINDOW + 1)]),
            Violation::WindowTooLarge,
        ),
        // Data before the answer.
        (
            Side::Server,
            encoded(&[open(1, 1), data(1, 1)]),
            Violation::WrongState,
        ),
        (
            Side::Client,
            encoded(&[open(1, 1)]),
            Violation::ServerOpened,
        ),
        (
            Side::Client,
            encoded(&[Frame::Accept {
                channel: 1,
                window: 1,
            }]),
            Violation::NeverOpened,
        ),
    ] {
        let (connection, mut far) = raw(side).await;
        far.write_all(&bytes).await.unwrap();
        assert_eq!(connection.ended().await, End::Violation(violation));
    }

    let (server, mut far) = raw(Side::Server).await;
    far.write_all(&encoded(&[open(1, 1)])).await.unwrap();
    let mut channel = server.next().await.unwrap().accept();
    far.read_exact(&mut [0; 12]).await.unwrap();
    // The window exactly, and then one byte more.
    let mut left = limits::BASE_WINDOW as usize;
    while left > 0 {
        let count = left.min(limits::FRAME_DATA);
        far.write_all(&encoded(&[data(1, count)])).await.unwrap();
        left -= count;
    }
    far.write_all(&encoded(&[data(1, 1)])).await.unwrap();
    assert_eq!(server.ended().await, End::Violation(Violation::OverWindow));
    let mut read = Vec::new();
    assert!(channel.read_to_end(&mut read).await.is_err());
    assert_eq!(read.len(), limits::BASE_WINDOW as usize);
}

#[tokio::test]
async fn opening_and_giving_up_in_a_loop_fills_nothing() {
    // The client never reads. Its answers must not pile up at the server.
    let (server, mut far) = raw(Side::Server).await;
    let mut bytes = Vec::new();
    for channel in 1..=20_000 {
        Frame::Open {
            channel,
            // Unknown, so that each one gets a refusal.
            kind: 999,
            window: 1,
            data: b"",
        }
        .encode(&mut bytes);
    }
    // The pipe holds the answers. A second one has no room for them.
    far.write_all(&bytes).await.unwrap();
    channel_answers(&mut far).await;
    drop(server);

    let now = Instant::now();
    let mut mux = Mux::new(Side::Server, now);
    let mut opened = 0;
    let end = loop {
        opened += 1;
        let open = Frame::Open {
            channel: opened,
            kind: 999,
            window: 1,
            data: b"",
        };
        if let Err(end) = mux.handle(open, now) {
            break end;
        }
        mux.check();
    };
    assert_eq!(end, End::Violation(Violation::TooManyOpens));
    assert_eq!(opened as usize, limits::CHANNELS + 1);

    // One that gives up each channel again is correct, and holds nothing.
    let mut mux = Mux::new(Side::Server, now);
    for channel in 1..=20_000 {
        for kind in [999, Kind::Files.code()] {
            let channel = channel * 2 - u32::from(kind == 999);
            mux.handle(
                Frame::Open {
                    channel,
                    kind,
                    window: 1,
                    data: b"",
                },
                now,
            )
            .unwrap();
            mux.handle(Frame::Reset { channel, code: 1 }, now).unwrap();
        }
    }
    mux.check();
    assert_eq!(mux.channels(), 0);
    assert!(!mux.has_output());
}

/// Reads refusals until none comes.
async fn channel_answers(far: &mut DuplexStream) {
    let mut out = vec![0; 65_536];
    while let Ok(Ok(1..)) = timeout(Duration::from_millis(200), far.read(&mut out)).await {}
}

#[tokio::test(start_paused = true)]
async fn a_connection_without_work_stays_up_by_its_signs_of_life() {
    let (client, server) = piped();
    tokio::time::sleep(Duration::from_secs(3600)).await;
    channel(&client, &server, Kind::Status).await;
}

#[tokio::test(start_paused = true)]
async fn a_side_that_gives_no_sign_is_dead_after_six_seconds() {
    let start = Instant::now();
    let (server, mut far) = raw(Side::Server).await;
    assert_eq!(server.ended().await, End::Silent);
    assert_eq!(start.elapsed().as_secs(), 6);
    // It was asked first.
    let mut asked = Vec::new();
    far.read_to_end(&mut asked).await.unwrap();
    assert_eq!(
        asked,
        encoded(&[
            Frame::Ping(1u64.to_le_bytes()),
            Frame::Ping(2u64.to_le_bytes())
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn a_side_that_never_reads_is_found_too() {
    // The pipe is full at once, so not even the `PING` gets through.
    let (near, _far) = tokio::io::duplex(1000);
    let client = Connection::start(near, Side::Client);
    let start = Instant::now();
    let opens = (0..100).map(|_| client.open(Kind::Status, &[0; 1000]));
    let results = futures::future::join_all(opens).await;
    assert!(
        results
            .into_iter()
            .all(|r| r.err() == Some(OpenError::Ended(End::Silent)))
    );
    assert_eq!(start.elapsed().as_secs(), 6);
}

#[tokio::test]
async fn a_side_that_stood_still_itself_asks_before_it_gives_up() {
    let start = Instant::now();
    let mut mux = Mux::new(Side::Client, start);
    let late = start + Duration::from_secs(600);
    mux.tick(late).unwrap();
    assert!(mux.has_output(), "it asks");
    mux.tick(late + Duration::from_millis(3900)).unwrap();
    assert_eq!(
        mux.tick(late + Duration::from_secs(4)),
        Err(End::Silent),
        "no answer came"
    );
}

// ---- The order (C18), without I/O ----------------------------------------

#[test]
fn interactive_data_goes_first_and_bulk_data_never_stands_still() {
    let now = Instant::now();
    let cx = &mut std::task::Context::from_waker(std::task::Waker::noop());
    let mut mux = Mux::new(Side::Client, now);
    let open = |mux: &mut Mux, kind| {
        let channel = mux.open(kind, b"", now).unwrap();
        let mut out = Vec::new();
        assert!(mux.next_frame(&mut out));
        let window = limits::MAX_WINDOW;
        mux.handle(Frame::Accept { channel, window }, now).unwrap();
        channel
    };
    let files = open(&mut mux, Kind::Files);
    let forward = open(&mut mux, Kind::Forward);
    let vnc = open(&mut mux, Kind::Vnc);
    let command = open(&mut mux, Kind::Command);
    let full = vec![0; limits::SEND_BUFFER];
    let sent = |mux: &mut Mux| {
        let mut out = Vec::new();
        mux.next_frame(&mut out)
            .then(|| (u32::from_le_bytes(out[4..8].try_into().unwrap()), out[2]))
    };
    for channel in [files, forward] {
        assert!(mux.poll_write(channel, cx, &full).is_ready());
    }
    // Bulk channels take turns.
    let turns: Vec<_> = (0..4).map(|_| sent(&mut mux).unwrap().0).collect();
    assert_eq!(turns, [files, forward, files, forward]);
    // A key press waits for no other frame.
    assert!(mux.poll_write(command, cx, b"k").is_ready());
    assert_eq!(sent(&mut mux).unwrap().0, command);
    assert_eq!(sent(&mut mux).unwrap().0, files);
    // One of eight frames is a bulk frame, and interactive ones take turns.
    for channel in [vnc, command] {
        assert!(mux.poll_write(channel, cx, &full).is_ready());
    }
    let turns: Vec<_> = (0..16).map(|_| sent(&mut mux).unwrap().0).collect();
    let bulk: Vec<_> = (0..16)
        .filter(|n| [files, forward].contains(&turns[*n]))
        .collect();
    assert_eq!(bulk, [7, 15], "{turns:?}");
    assert_eq!(turns.iter().filter(|c| **c == vnc).count(), 7);
    // Control goes before all data.
    mux.handle(Frame::Ping([1; 8]), now).unwrap();
    assert_eq!(sent(&mut mux).unwrap().0, 0);
    mux.reset(vnc, ResetCode::Cancelled);
    assert_eq!(sent(&mut mux).unwrap(), (vnc, 7));
    mux.check();
}

#[test]
fn windows_grow_out_of_one_store_and_give_it_back() {
    let now = Instant::now();
    let cx = &mut std::task::Context::from_waker(std::task::Waker::noop());
    let mut mux = Mux::new(Side::Server, now);
    let mut windows = Vec::new();
    let mut out = Vec::new();
    // 1 MiB each, of which 64 KiB do not come from the store.
    for channel in 1..=40 {
        let open = Frame::Open {
            channel,
            kind: Kind::Files.code(),
            window: 0,
            data: b"",
        };
        mux.handle(open, now).unwrap();
        mux.next_offer().unwrap();
        mux.accept(channel, now);
        out.clear();
        assert!(mux.next_frame(&mut out));
        windows.push(u32::from_le_bytes(out[8..12].try_into().unwrap()));
        mux.check();
    }
    assert!(windows[..34].iter().all(|w| *w == limits::BULK_WINDOW));
    assert!(windows[35..].iter().all(|w| *w == limits::BASE_WINDOW));
    let total: u32 = windows.iter().sum();
    assert_eq!(total, limits::WINDOW_STORE + 40 * limits::BASE_WINDOW);

    // With an empty store a fast reader gets no more.
    let mut read = |mux: &mut Mux, channel: u32, len: usize, now: Instant| {
        let mut left = len;
        while left > 0 {
            let count = left.min(limits::FRAME_DATA);
            let data = &[0; limits::FRAME_DATA][..count];
            mux.handle(Frame::Data { channel, data }, now).unwrap();
            left -= count;
        }
        assert!(
            mux.poll_read(channel, cx, &mut vec![0; len], now)
                .is_ready()
        );
        let mut out = Vec::new();
        assert!(mux.next_frame(&mut out));
        assert_eq!(out[2], 5, "the window opens again");
        u32::from_le_bytes(out[8..12].try_into().unwrap())
    };
    assert_eq!(read(&mut mux, 40, 32_768, now), 32_768);

    // One channel ends, and its part goes to the next that is fast.
    mux.handle(
        Frame::Reset {
            channel: 1,
            code: 1,
        },
        now,
    )
    .unwrap();
    mux.release(1, now);
    assert_eq!(read(&mut mux, 40, 32_768, now), 32_768 + 65_536);
    // A slow one does not grow.
    let later = now + limits::WINDOW_GROWS_WITHIN;
    assert_eq!(read(&mut mux, 40, 65_536, later), 65_536);
    mux.check();
}
