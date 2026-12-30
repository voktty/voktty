//! Cross-platform SSH Proxy Connector for Voktty.
//!
//! Provides support for routing SSH connections through:
//! - HTTP / HTTPS CONNECT proxies (RFC 7231 / RFC 2817) with optional Basic Authentication
//! - SOCKS5 proxies (RFC 1928 / RFC 1929) with optional Username/Password Authentication
//! - SOCKS4 / SOCKS4a proxies
//!
//! Supports both:
//! 1. CLI mode (`maybe_run`): Executed by OpenSSH via `ProxyCommand`, bridging stdin/stdout.
//! 2. Async mode (`connect_via_proxy`): Used directly by `ssh_native` (`russh`).

use std::net::Ipv4Addr;
use tokio::io::{AsyncRead, AsyncWrite};

pub trait SshStream: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> SshStream for T {}
use std::time::Duration;

use base64::Engine;

use crate::modules::ssh_native::types::{SshErrorCode, SshNativeError, SshNativeProxy};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

/// Builds the OpenSSH `ProxyCommand` string invoking the Voktty binary in `ssh-proxy` mode.
pub fn build_proxy_command(
    proxy: &crate::modules::remote::RemoteSshProxy,
) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot resolve current executable path for ProxyCommand: {e}"))?;
    let exe_str = exe.to_string_lossy().replace('\\', "/");

    if !matches!(proxy.proxy_type.as_str(), "http" | "https" | "socks5" | "socks4") {
        return Err("Unsupported SSH proxy protocol.".into());
    }
    if proxy.port == 0 || proxy.host.is_empty() || !proxy.host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c)) {
        return Err("Invalid SSH proxy address".into());
    }
    if exe_str.contains(['"', '$', '\x60', '%', '\n', '\r']) {
        return Err("Unsupported executable path for SSH proxy".into());
    }
    Ok(format!(
        "\"{exe_str}\" ssh-proxy --type {} --proxy-host {} --proxy-port {} %h %p",
        proxy.proxy_type, proxy.host, proxy.port
    ))
}

pub(crate) fn configure_proxy(command: &mut std::process::Command, connection: &crate::modules::remote::RemoteSshConnection) {
    if let Some(proxy) = connection.proxy.as_ref().filter(|p| p.enabled) {
        command.env("VOKTTY_PROXY_USER", proxy.user.as_deref().unwrap_or_default());
        command.env("VOKTTY_PROXY_PASSWORD", proxy.password.as_deref().unwrap_or_default());
    }
}

/// Invoked from `main()` before GUI initialization if invoked in `ssh-proxy` mode.
pub fn maybe_run() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 || args[1] != "ssh-proxy" {
        return None;
    }

    Some(match run_cli_proxy(&args[2..]) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("[voktty ssh-proxy] error: {err}");
            1
        }
    })
}

fn run_cli_proxy(args: &[String]) -> Result<(), String> {
    let mut proxy_type = "http".to_string();
    let mut proxy_host = String::new();
    let mut proxy_port: u16 = 8080;
    let proxy_user = std::env::var("VOKTTY_PROXY_USER").ok().filter(|v| !v.is_empty());
    let proxy_password = std::env::var("VOKTTY_PROXY_PASSWORD").ok().filter(|v| !v.is_empty());
    let mut positionals = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--type" => {
                i += 1;
                if i < args.len() {
                    proxy_type = args[i].clone();
                }
            }
            "--proxy-host" => {
                i += 1;
                if i < args.len() {
                    proxy_host = args[i].clone();
                }
            }
            "--proxy-port" => {
                i += 1;
                if i < args.len() {
                    proxy_port = args[i].parse().unwrap_or(8080);
                }
            }
            other => {
                if !other.starts_with("--") {
                    positionals.push(other.to_string());
                }
            }
        }
        i += 1;
    }

    if positionals.len() < 2 {
        return Err(format!(
            "insufficient arguments: expected target host and port, got {:?}",
            positionals
        ));
    }

    let target_host = &positionals[0];
    let target_port: u16 = positionals[1]
        .parse()
        .map_err(|_| format!("invalid target port: {}", positionals[1]))?;

    let proxy = SshNativeProxy {
        enabled: true, proxy_type, host: proxy_host, port: proxy_port,
        user: proxy_user, password: proxy_password,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all().build().map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        let stream = connect_via_proxy(&proxy, target_host, target_port).await.map_err(|e| e.message)?;
        let (mut reader, mut writer) = tokio::io::split(stream);
        let mut input = tokio::io::stdin();
        let mut output = tokio::io::stdout();
        tokio::select! {
            result = tokio::io::copy(&mut input, &mut writer) => result,
            result = tokio::io::copy(&mut reader, &mut output) => result,
        }.map(|_| ()).map_err(|e| e.to_string())
    });
    // The stdin worker can still be blocked when the proxy closes first.
    runtime.shutdown_background();
    result
}

/// Asynchronously connects through a proxy for `ssh_native` (russh).
pub async fn connect_via_proxy(
    proxy: &SshNativeProxy,
    target_host: &str,
    target_port: u16,
) -> Result<Box<dyn SshStream>, SshNativeError> {
    tokio::time::timeout(CONNECT_TIMEOUT + HANDSHAKE_TIMEOUT, negotiate(proxy, target_host, target_port))
        .await.map_err(|_| SshNativeError::new(SshErrorCode::Timeout, "SSH proxy handshake timed out"))?
}

async fn negotiate(
    proxy: &SshNativeProxy,
    target_host: &str,
    target_port: u16,
) -> Result<Box<dyn SshStream>, SshNativeError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    if !matches!(proxy.proxy_type.as_str(), "http" | "https" | "socks4" | "socks5") {
        return Err(SshNativeError::new(SshErrorCode::Unreachable, "Unsupported SSH proxy protocol.".to_string()));
    }
    let proxy_addr = format!("{}:{}", proxy.host, proxy.port);
    let tcp =
        tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect((proxy.host.as_str(), proxy.port)))
            .await
            .map_err(|_| {
                SshNativeError::new(
                    SshErrorCode::Timeout,
                    format!("connection to proxy {proxy_addr} timed out"),
                )
            })?
            .map_err(|e| {
                SshNativeError::new(
                    SshErrorCode::Unreachable,
                    format!("cannot connect to proxy {proxy_addr}: {e}"),
                )
            })?;

    let mut stream: Box<dyn SshStream> = if proxy.proxy_type == "https" {
        use tokio_rustls::{rustls, TlsConnector};
        let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into()
        ).with_safe_default_protocol_versions()
            .map_err(|e| SshNativeError::new(SshErrorCode::Config, e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(proxy.host.clone())
            .map_err(|e| SshNativeError::new(SshErrorCode::Config, e.to_string()))?;
        Box::new(TlsConnector::from(std::sync::Arc::new(config)).connect(name, tcp).await
            .map_err(|e| SshNativeError::new(SshErrorCode::Protocol, format!("HTTPS proxy TLS: {e}")))?)
    } else {
        Box::new(tcp)
    };
    match proxy.proxy_type.as_str() {
        "socks5" => {
            let has_auth = proxy.user.is_some() || proxy.password.is_some();
            if has_auth {
                stream
                    .write_all(&[0x05, 0x02, 0x00, 0x02])
                    .await
                    .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;
            } else {
                stream
                    .write_all(&[0x05, 0x01, 0x00])
                    .await
                    .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;
            }
            stream
                .flush()
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;

            let mut method_resp = [0u8; 2];
            stream.read_exact(&mut method_resp).await.map_err(|e| {
                SshNativeError::new(
                    SshErrorCode::Protocol,
                    format!("SOCKS5 greeting failed: {e}"),
                )
            })?;

            if method_resp[1] == 0x02 {
                let u = proxy.user.as_deref().unwrap_or("");
                let p = proxy.password.as_deref().unwrap_or("");
                if u.len() > 255 || p.len() > 255 {
                    return Err(SshNativeError::new(SshErrorCode::Config, "SOCKS5 credentials exceed 255 bytes"));
                }
                let mut auth_pkt = vec![0x01, u.len() as u8];
                auth_pkt.extend_from_slice(u.as_bytes());
                auth_pkt.push(p.len() as u8);
                auth_pkt.extend_from_slice(p.as_bytes());

                stream
                    .write_all(&auth_pkt)
                    .await
                    .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;
                stream
                    .flush()
                    .await
                    .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;

                let mut auth_resp = [0u8; 2];
                stream.read_exact(&mut auth_resp).await.map_err(|e| {
                    SshNativeError::new(SshErrorCode::Protocol, format!("SOCKS5 auth failed: {e}"))
                })?;
                if auth_resp[1] != 0x00 {
                    return Err(SshNativeError::new(
                        SshErrorCode::AuthFailed,
                        "SOCKS5 proxy username/password authentication rejected",
                    ));
                }
            } else if method_resp[1] != 0x00 {
                return Err(SshNativeError::new(
                    SshErrorCode::AuthFailed,
                    format!(
                        "no acceptable SOCKS5 authentication method (0x{:02x})",
                        method_resp[1]
                    ),
                ));
            }

            let mut connect_pkt = vec![0x05, 0x01, 0x00];
            if let Ok(ip4) = target_host.parse::<Ipv4Addr>() {
                connect_pkt.push(0x01);
                connect_pkt.extend_from_slice(&ip4.octets());
            } else if let Ok(ip6) = target_host.parse::<std::net::Ipv6Addr>() {
                connect_pkt.push(0x04);
                connect_pkt.extend_from_slice(&ip6.octets());
            } else {
                connect_pkt.push(0x03);
                let host_bytes = target_host.as_bytes();
                if host_bytes.len() > 255 {
                    return Err(SshNativeError::new(
                        SshErrorCode::Config,
                        "target host name too long for SOCKS5",
                    ));
                }
                connect_pkt.push(host_bytes.len() as u8);
                connect_pkt.extend_from_slice(host_bytes);
            }
            connect_pkt.extend_from_slice(&target_port.to_be_bytes());

            stream
                .write_all(&connect_pkt)
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;
            stream
                .flush()
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;

            let mut resp_header = [0u8; 4];
            stream.read_exact(&mut resp_header).await.map_err(|e| {
                SshNativeError::new(
                    SshErrorCode::Protocol,
                    format!("SOCKS5 connect response failed: {e}"),
                )
            })?;

            if resp_header[1] != 0x00 {
                return Err(SshNativeError::new(
                    SshErrorCode::Unreachable,
                    format!(
                        "SOCKS5 proxy connect failed with error code 0x{:02x}",
                        resp_header[1]
                    ),
                ));
            }

            // Drain bind address
            match resp_header[3] {
                0x01 => {
                    let mut discard = [0u8; 6];
                    stream
                        .read_exact(&mut discard)
                        .await
                        .map_err(|e| SshNativeError::new(SshErrorCode::Protocol, e.to_string()))?;
                }
                0x04 => {
                    let mut discard = [0u8; 18];
                    stream
                        .read_exact(&mut discard)
                        .await
                        .map_err(|e| SshNativeError::new(SshErrorCode::Protocol, e.to_string()))?;
                }
                0x03 => {
                    let mut len = [0u8; 1];
                    stream
                        .read_exact(&mut len)
                        .await
                        .map_err(|e| SshNativeError::new(SshErrorCode::Protocol, e.to_string()))?;
                    let mut discard = vec![0u8; len[0] as usize + 2];
                    stream
                        .read_exact(&mut discard)
                        .await
                        .map_err(|e| SshNativeError::new(SshErrorCode::Protocol, e.to_string()))?;
                }
                _ => {}
            }
        }
        "socks4" | "socks4a" => {
            let mut pkt = vec![0x04, 0x01];
            pkt.extend_from_slice(&target_port.to_be_bytes());
            if let Ok(ip4) = target_host.parse::<Ipv4Addr>() {
                pkt.extend_from_slice(&ip4.octets());
                if let Some(u) = &proxy.user {
                    pkt.extend_from_slice(u.as_bytes());
                }
                pkt.push(0x00);
            } else {
                pkt.extend_from_slice(&[0, 0, 0, 1]);
                if let Some(u) = &proxy.user {
                    pkt.extend_from_slice(u.as_bytes());
                }
                pkt.push(0x00);
                pkt.extend_from_slice(target_host.as_bytes());
                pkt.push(0x00);
            }

            stream
                .write_all(&pkt)
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;
            stream
                .flush()
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;

            let mut resp = [0u8; 8];
            stream.read_exact(&mut resp).await.map_err(|e| {
                SshNativeError::new(
                    SshErrorCode::Protocol,
                    format!("SOCKS4 response error: {e}"),
                )
            })?;
            if resp[1] != 0x5a {
                return Err(SshNativeError::new(
                    SshErrorCode::Unreachable,
                    format!("SOCKS4 request rejected (code 0x{:02x})", resp[1]),
                ));
            }
        }
        _ => {
            // HTTP / HTTPS CONNECT
            let mut req = format!(
                "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\nUser-Agent: Voktty-SSH-Proxy\r\nProxy-Connection: Keep-Alive\r\n"
            );

            if let Some(u) = &proxy.user {
                let p = proxy.password.as_deref().unwrap_or("");
                let raw = format!("{u}:{p}");
                let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
                req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
            }
            req.push_str("\r\n");

            stream
                .write_all(req.as_bytes())
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;
            stream
                .flush()
                .await
                .map_err(|e| SshNativeError::new(SshErrorCode::Unreachable, e.to_string()))?;

            let mut response_buf = [0u8; 4096];
            let mut total_read = 0;

            loop {
                let n = stream
                    .read(&mut response_buf[total_read..=total_read])
                    .await
                    .map_err(|e| {
                        SshNativeError::new(
                            SshErrorCode::Protocol,
                            format!("failed reading HTTP response: {e}"),
                        )
                    })?;
                if n == 0 {
                    return Err(SshNativeError::new(
                        SshErrorCode::Unreachable,
                        "proxy closed connection during HTTP CONNECT handshake",
                    ));
                }
                total_read += n;

                if response_buf[..total_read].ends_with(b"\r\n\r\n") {
                    let header_str = String::from_utf8_lossy(&response_buf[..total_read]);
                    let first_line = header_str.lines().next().unwrap_or("");
                    if !first_line.contains(" 200") {
                        if first_line.contains(" 407") {
                            return Err(SshNativeError::new(
                                SshErrorCode::AuthFailed,
                                "HTTP proxy authentication failed (407 Proxy Authentication Required)",
                            ));
                        }
                        return Err(SshNativeError::new(
                            SshErrorCode::Unreachable,
                            format!("HTTP proxy CONNECT failed: {first_line}"),
                        ));
                    }
                    break;
                }

                if total_read >= response_buf.len() {
                    return Err(SshNativeError::new(
                        SshErrorCode::Protocol,
                        "HTTP proxy response header exceeded limit",
                    ));
                }
            }
        }
    }

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_ssh_proxy_command_with_all_parameters() {
        let proxy = crate::modules::remote::RemoteSshProxy {
            enabled: true,
            proxy_type: "socks5".to_string(),
            host: "10.0.0.1".to_string(),
            port: 1080,
            user: Some("proxyuser".to_string()),
            password: Some("proxypass".to_string()),
        };

        let cmd = build_proxy_command(&proxy).unwrap();
        assert!(cmd.contains("ssh-proxy"));
        assert!(cmd.contains("--type socks5"));
        assert!(cmd.contains("--proxy-host 10.0.0.1"));
        assert!(cmd.contains("--proxy-port 1080"));
        assert!(!cmd.contains("proxyuser"));
        assert!(!cmd.contains("proxypass"));
        assert!(cmd.ends_with("%h %p"));
    }

    #[tokio::test]
    async fn connect_preserves_ssh_banner_in_same_packet() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = SshNativeProxy {
            enabled: true, proxy_type: "http".into(), host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(), user: None, password: None,
        };
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r\nSSH-2.0").await.unwrap();
        });
        let mut client = connect_via_proxy(&proxy, "localhost", 22).await.unwrap();
        let mut banner = String::new();
        client.read_to_string(&mut banner).await.unwrap();
        assert_eq!(banner, "SSH-2.0");
        server.await.unwrap();
    }
}
