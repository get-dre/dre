//! DRE destination plugin `ftp`: plain FTP or explicit FTPS (`AUTH TLS`).
//!
//! Profile target fields: `host`, `port` (21), `username`, `password`, `passive` (default true),
//! `tls`: `none` (default) or `explicit`, and `tls_accept_invalid_certs` (default false, for
//! servers with self-signed certificates). Missing remote directories are created.
//!
//! FTPS data connections resume the control connection's TLS session, as most servers require
//! (vsftpd's `require_ssl_reuse`). A failed upload removes the partial remote file when it can.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;

use dre_protocol::msg::{ConnectionField, FieldKind};
use dre_protocol::plugin::{
    About, Delivery, Destination, PluginError, Result, conn_bool, conn_required, conn_str, serve_destination,
};
use serde_json::{Map, Value};
use std::sync::Arc;

use dre_protocol::delivery::{self, Caps, Rules, Store, StoreError, deliver};
use dre_protocol::options::OptionField;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::BuilderVerifierExt;
use suppaftp::{Mode, RustlsConnector, RustlsFtpStream};

struct Ftp;

/// Connects to the first of `host`'s addresses that answers, like `TcpStream::connect` does:
/// `localhost` resolves to both `::1` and `127.0.0.1`, and a server may listen on only one.
/// `rules` gives the connect timeout and the no-progress timeout, for the control connection and
/// passive data connections.
fn connect(host: &str, port: u16, rules: &Rules) -> std::result::Result<RustlsFtpStream, String> {
    let mut last = None;
    for addr in (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("can't resolve {host}: {e}"))?
    {
        match RustlsFtpStream::connect_timeout(addr, rules.connect_timeout) {
            Ok(ftp) => {
                let _ = ftp.get_ref().set_read_timeout(Some(rules.timeout));
                let _ = ftp.get_ref().set_write_timeout(Some(rules.timeout));
                let (connect_timeout, timeout) = (rules.connect_timeout, rules.timeout);
                return Ok(ftp.passive_stream_builder(move |addr| {
                    let s = TcpStream::connect_timeout(&addr, connect_timeout)
                        .map_err(suppaftp::FtpError::ConnectionError)?;
                    let _ = s.set_read_timeout(Some(timeout));
                    let _ = s.set_write_timeout(Some(timeout));
                    Ok(s)
                }));
            }
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(e) => format!("can't connect to {host}:{port}: {e}"),
        None => format!("can't resolve {host}"),
    })
}

/// The TLS setup for control and data connections. One config is shared by both, so its
/// session cache lets the data connections resume the control connection's session.
///
/// TLS 1.2 first: under TLS 1.3 the server sends session tickets on every data connection,
/// which nothing reads, so closing it resets the connection and vsftpd fails the upload.
/// `tls13` is the fallback for servers that only speak TLS 1.3.
fn tls_config(accept_invalid: bool, tls13: bool) -> std::result::Result<Arc<ClientConfig>, String> {
    // Deprecated in rustls 0.23.48 for lacking post-quantum key exchange; the ring backend has
    // no other provider, and we use TLS 1.2 first.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let versions: &[&rustls::SupportedProtocolVersion] = if tls13 {
        &[&rustls::version::TLS13]
    } else {
        &[&rustls::version::TLS12]
    };
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(versions)
        .map_err(|e| e.to_string())?;
    let config = if accept_invalid {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
            .with_no_client_auth()
    } else {
        builder
            .with_platform_verifier()
            .map_err(|e| format!("can't load the system's certificates: {e}"))?
            .with_no_client_auth()
    };
    Ok(Arc::new(config))
}

/// `tls_accept_invalid_certs: true`: any certificate and host name, signatures still checked.
#[derive(Debug)]
struct AcceptAny(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn upload(
    local: &Path,
    remote: &str,
    c: &Map<String, Value>,
    options: &Map<String, Value>,
) -> Result<String> {
    let host = conn_required(c, "host")?;
    let port: u16 = match c.get("port") {
        Some(Value::Number(n)) => n
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or("`port` must be a port number")?,
        Some(Value::String(s)) => s.parse().map_err(|_| format!("invalid `port` `{s}`"))?,
        _ => 21,
    };
    let user = conn_required(c, "username")?;
    let tls = conn_str(c, "tls").unwrap_or("none");
    if !matches!(tls, "none" | "explicit") {
        return Err(format!("unknown `tls` `{tls}` (none or explicit)").into());
    }
    if tls == "none" && conn_str(c, "password").is_some_and(|p| !p.is_empty()) {
        dre_protocol::log::warn!(
            "FTP sends the password and the file in plain text; set `tls: explicit` (FTPS) if the server supports it."
        );
    }
    let (rules, _) = Rules::from_settings(Rules::default(), c, options, &[])?;
    let mut store = FtpStore {
        c,
        host,
        port,
        user,
        rules: &rules,
        ftp: None,
    };
    let delivered = deliver(&mut store, local, remote, &rules).map_err(PluginError::from)?;
    if let Some(mut ftp) = store.ftp.take() {
        let _ = ftp.quit();
    }
    Ok(format!(
        "ftp://{user}@{host}:{port}/{}",
        delivered.path.trim_start_matches('/')
    ))
}

/// The FTP server, as the shared delivery rules' store. It connects on first use, and again after
/// a temporary error (`reset`). FTP can't create a file only if it's missing, nor rename without
/// replacing, so the rules look first.
struct FtpStore<'a> {
    c: &'a Map<String, Value>,
    host: &'a str,
    port: u16,
    user: &'a str,
    rules: &'a Rules,
    ftp: Option<RustlsFtpStream>,
}

fn failed(what: &str, path: &str, e: impl std::fmt::Display) -> StoreError {
    StoreError::Failed(format!("can't {what} {path}: {e}"))
}

/// A failed command: a dropped connection or a 4xx reply (the server says try later) may work
/// on a new connection.
fn ftp_failed(what: &str, path: &str, e: suppaftp::FtpError) -> StoreError {
    let m = format!("can't {what} {path}: {e}");
    match &e {
        suppaftp::FtpError::ConnectionError(io) if delivery::is_connection_error(io) => {
            StoreError::temporary(m)
        }
        suppaftp::FtpError::UnexpectedResponse(r) if (400..500).contains(&r.status.code()) => {
            StoreError::temporary(m)
        }
        _ => StoreError::Failed(m),
    }
}

impl FtpStore<'_> {
    /// The control connection, connecting and signing in first if there's none.
    fn ftp(&mut self) -> std::result::Result<&mut RustlsFtpStream, StoreError> {
        if self.ftp.is_none() {
            self.ftp = Some(self.connect()?);
        }
        Ok(self.ftp.as_mut().expect("connected"))
    }

    fn connect(&self) -> std::result::Result<RustlsFtpStream, StoreError> {
        let (c, host, port, user) = (self.c, self.host, self.port, self.user);
        let rules = self.rules;
        let mut ftp = connect(host, port, rules).map_err(StoreError::temporary)?;
        if conn_str(c, "tls") == Some("explicit") {
            let accept_invalid = conn_bool(c, "tls_accept_invalid_certs").unwrap_or(false);
            let config = |tls13| tls_config(accept_invalid, tls13).map_err(StoreError::Failed);
            ftp = match ftp.into_secure(RustlsConnector::from(config(false)?), host) {
                Ok(f) => f,
                Err(e12) => {
                    // Maybe a TLS 1.3-only server: once more, on a new connection.
                    let again = connect(host, port, rules).map_err(StoreError::temporary)?;
                    again
                        .into_secure(RustlsConnector::from(config(true)?), host)
                        .map_err(|_| {
                            StoreError::Failed(format!(
                                "{host}:{port} didn't accept explicit FTPS (AUTH TLS): {e12}"
                            ))
                        })?
                }
            };
        }
        let password = conn_str(c, "password").unwrap_or("");
        ftp.login(user, password).map_err(|e| match e {
            suppaftp::FtpError::UnexpectedResponse(_) => {
                StoreError::Failed(format!("{host}:{port} refused the credentials for `{user}`: {e}"))
            }
            e => ftp_failed("sign in to", host, e),
        })?;
        ftp.set_mode(if conn_bool(c, "passive").unwrap_or(true) {
            Mode::Passive
        } else {
            Mode::Active
        });
        ftp.transfer_type(suppaftp::types::FileType::Binary)
            .map_err(|e| ftp_failed("set binary mode on", host, e))?;
        Ok(ftp)
    }

    /// Create `path`'s missing parent folders (each prefix in turn; ones that exist fail
    /// harmlessly).
    fn make_parents(&mut self, path: &str) -> std::result::Result<(), StoreError> {
        let Some((dir, _)) = path.rsplit_once('/') else {
            return Ok(());
        };
        let ftp = self.ftp()?;
        let mut prefix = String::new();
        if dir.starts_with('/') {
            prefix.push('/');
        }
        for part in dir.split('/').filter(|p| !p.is_empty()) {
            if !prefix.is_empty() && !prefix.ends_with('/') {
                prefix.push('/');
            }
            prefix.push_str(part);
            let _ = ftp.mkdir(&prefix);
        }
        Ok(())
    }
}

impl Store for FtpStore<'_> {
    fn caps(&self) -> Caps {
        Caps::default()
    }

    fn write(&mut self, local: &Path, remote: &str, _exclusive: bool) -> std::result::Result<(), StoreError> {
        self.make_parents(remote)?;
        let mut f = std::fs::File::open(local)
            .map_err(|e| StoreError::Failed(format!("can't read {}: {e}", local.display())))?;
        self.ftp()?
            .put_file(remote, &mut f)
            .map(|_| ())
            .map_err(|e| ftp_failed("upload to", remote, e))
    }

    fn rename(&mut self, from: &str, to: &str, replace: bool) -> std::result::Result<(), StoreError> {
        self.make_parents(to)?;
        let ftp = self.ftp()?;
        match ftp.rename(from, to) {
            Ok(()) => Ok(()),
            // A server whose rename won't replace a file: remove it, then rename.
            Err(_) if replace && ftp.size(to).is_ok() => {
                ftp.rm(to).map_err(|e| failed("replace", to, e))?;
                ftp.rename(from, to).map_err(|e| ftp_failed("rename to", to, e))
            }
            Err(e) => Err(ftp_failed("rename to", to, e)),
        }
    }

    fn exists(&mut self, remote: &str) -> std::result::Result<bool, StoreError> {
        Ok(self.ftp()?.size(remote).is_ok())
    }

    fn delete(&mut self, remote: &str) -> std::result::Result<(), StoreError> {
        if let Some(ftp) = self.ftp.as_mut() {
            let _ = ftp.rm(remote);
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.ftp = None;
    }
}

impl Destination for Ftp {
    fn connection_fields(&self) -> Vec<ConnectionField> {
        vec![
            ConnectionField::new("host", "FTP server").required(),
            ConnectionField::new("port", "port")
                .default(21)
                .kind(FieldKind::Integer),
            ConnectionField::new("username", "user name").required(),
            ConnectionField::new("password", "password").secret(),
            ConnectionField::new("tls", "none or explicit (FTPS)")
                .default("none")
                .choices(&["none", "explicit"]),
            ConnectionField::new("passive", "passive mode (default true)")
                .kind(FieldKind::Boolean)
                .manual(),
            ConnectionField::new(
                "tls_accept_invalid_certs",
                "accept a self-signed server certificate",
            )
            .kind(FieldKind::Boolean)
            .manual(),
        ]
        .into_iter()
        .chain(delivery::connection_fields())
        .collect()
    }

    /// `if_exists`, `atomic` and `temp_dir` (the shared delivery rules).
    fn options(&self) -> Vec<OptionField> {
        delivery::option_fields()
    }

    fn deliver_files(&mut self, d: &Delivery) -> Result<String> {
        let [f] = d.files.as_slice() else {
            return Err("ftp takes one file per delivery".into());
        };
        let remote = f.remote.as_deref().ok_or("ftp needs `output.destination.path`")?;
        upload(&f.local, remote, &d.connection, &d.options)
    }
}

fn main() {
    serve_destination(About::new("ftp", env!("CARGO_PKG_VERSION")), Ftp)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn connect_falls_back_to_the_next_resolved_address() {
        // Listen on IPv4 only; `localhost` often resolves to `::1` first.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"220 ready\r\n").unwrap();
        });
        super::connect("localhost", port, &dre_protocol::delivery::Rules::default()).unwrap();
        server.join().unwrap();
    }
}
