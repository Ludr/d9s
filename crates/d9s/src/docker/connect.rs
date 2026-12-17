use bollard::{API_DEFAULT_VERSION, Docker};

use crate::docker::endpoint::Endpoint;

const TIMEOUT_SECS: u64 = 120;

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("{0}")]
    Unsupported(String),
    #[error("cannot connect to {host}: {source}")]
    Bollard {
        host: String,
        source: bollard::errors::Error,
    },
}

/// Build a bollard client for the endpoint. bollard connects lazily, so this does not touch the engine.
pub fn connect(ep: &Endpoint) -> Result<Docker, ConnectError> {
    let host = ep.host.as_str();
    let wrap = |source| ConnectError::Bollard {
        host: host.to_string(),
        source,
    };
    if host.starts_with("ssh://") {
        return Err(ConnectError::Unsupported(
            "ssh contexts are not supported in this version".into(),
        ));
    }
    if host.starts_with("unix://") {
        #[cfg(unix)]
        return Docker::connect_with_socket(host, TIMEOUT_SECS, API_DEFAULT_VERSION).map_err(wrap);
        #[cfg(not(unix))]
        return Err(ConnectError::Unsupported(format!(
            "{host}: unix sockets are not available on this platform"
        )));
    }
    if host.starts_with("npipe://") {
        #[cfg(windows)]
        return Docker::connect_with_named_pipe(host, TIMEOUT_SECS, API_DEFAULT_VERSION)
            .map_err(wrap);
        #[cfg(not(windows))]
        return Err(ConnectError::Unsupported(format!(
            "{host}: named pipes are only available on Windows"
        )));
    }
    if host.starts_with("tcp://") || host.starts_with("http://") || host.starts_with("https://") {
        if let Some(tls) = &ep.tls {
            // bollard always verifies against a CA file. Without one there is nothing to verify
            // against, so refuse: a TLS endpoint must never fall back to plaintext.
            if !tls.ca.exists() {
                let why = if ep.skip_tls_verify {
                    "TLS without certificate verification (SkipTLSVerify, or DOCKER_TLS without DOCKER_TLS_VERIFY)"
                } else {
                    "TLS without a CA certificate"
                };
                return Err(ConnectError::Unsupported(format!(
                    "{host}: {why} is not supported; add {} to connect with verified TLS",
                    tls.ca.display()
                )));
            }
            let addr = host.replacen("tcp://", "https://", 1);
            return Docker::connect_with_ssl(
                &addr,
                &tls.key,
                &tls.cert,
                &tls.ca,
                TIMEOUT_SECS,
                API_DEFAULT_VERSION,
            )
            .map_err(wrap);
        }
        if host.starts_with("https://") {
            return Err(ConnectError::Unsupported(format!(
                "{host}: https needs TLS certificates (DOCKER_CERT_PATH)"
            )));
        }
        return Docker::connect_with_http(host, TIMEOUT_SECS, API_DEFAULT_VERSION).map_err(wrap);
    }
    Err(ConnectError::Unsupported(format!(
        "unsupported Docker host scheme: {host}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker::endpoint::{Endpoint, Source};

    fn ep(host: &str) -> Endpoint {
        Endpoint {
            context: None,
            host: host.into(),
            tls: None,
            skip_tls_verify: false,
            source: Source::HostFlag,
        }
    }

    #[test]
    fn connect_rejects_ssh() {
        assert!(matches!(
            connect(&ep("ssh://me@box")),
            Err(ConnectError::Unsupported(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn connect_builds_unix_client() {
        let d = tempfile::tempdir().unwrap();
        let sock = d.path().join("docker.sock");
        let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert!(connect(&ep(&format!("unix://{}", sock.display()))).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn connect_missing_socket_names_host() {
        let e = connect(&ep("unix:///nonexistent/docker.sock")).unwrap_err();
        assert!(e.to_string().contains("/nonexistent/docker.sock"), "{e}");
    }

    #[test]
    fn connect_builds_tcp_client() {
        assert!(connect(&ep("tcp://127.0.0.1:2375")).is_ok());
    }

    /// TLS endpoint whose directory holds only the given files.
    fn tls_ep(dir: &std::path::Path, files: &[&str], skip: bool) -> Endpoint {
        for f in files {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        Endpoint {
            tls: Some(crate::docker::endpoint::TlsFiles {
                ca: dir.join("ca.pem"),
                cert: dir.join("cert.pem"),
                key: dir.join("key.pem"),
            }),
            skip_tls_verify: skip,
            ..ep("tcp://127.0.0.1:2376")
        }
    }

    /// TLS without a CA cannot be verified: refuse rather than talk plaintext.
    #[test]
    fn connect_refuses_tls_without_ca() {
        let d = tempfile::tempdir().unwrap();
        let e = connect(&tls_ep(d.path(), &["cert.pem", "key.pem"], false)).unwrap_err();
        assert!(matches!(e, ConnectError::Unsupported(_)), "{e}");
        assert!(e.to_string().contains("ca.pem"), "{e}");
    }

    #[test]
    fn connect_refuses_skip_tls_verify_without_ca() {
        let d = tempfile::tempdir().unwrap();
        let e = connect(&tls_ep(d.path(), &[], true)).unwrap_err();
        assert!(matches!(e, ConnectError::Unsupported(_)), "{e}");
        assert!(e.to_string().contains("verification"), "{e}");
    }
}
